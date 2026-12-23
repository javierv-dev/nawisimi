//! Una sesión con el proceso del motor: lo lanza, espera su saludo, le envía pedidos y lo cierra.
//!
//! Todo lo que espera al motor tiene tiempo límite. `ChildStdout` no lo admite, así que un hilo lee
//! los mensajes y los pasa por un canal; el canal también avisa cuando el motor muere (se cierra).
//! Escribir el pedido en su entrada tampoco: si el motor no la lee y la tubería se llena, la
//! escritura se queda esperando, así que va en un hilo aparte y, si pasa el tiempo, se mata al motor,
//! lo que rompe la tubería y libera al hilo.

use std::io::BufReader;
use std::os::windows::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use nawisimi_core::ocr::OcrImage;
use nawisimi_ocr_protocol::{
    EngineError, Line, PROTOCOL_VERSION, ProtocolError, Response, read_response, write_recognize,
};

use crate::error_mode::spawn_quiet;
use crate::files::EngineFiles;
use crate::job::Job;

/// `CREATE_NO_WINDOW`: el motor es una aplicación de consola y sin esto Windows abriría una ventana.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Por qué falló un intercambio con el motor.
#[derive(Debug)]
pub enum ExchangeError {
    /// El motor murió o cerró sus pipes: no hay respuesta que esperar.
    Lost,
    /// No respondió a tiempo; se lo mata.
    Timeout,
    /// El motor respondió con un error tipado.
    Engine(EngineError),
    /// Habla otra versión del protocolo.
    WrongVersion(u16),
    /// Respondió algo que el protocolo no admite en ese momento.
    Protocol(String),
    /// No se pudo lanzar el proceso.
    Spawn(String),
}

pub struct Session {
    child: Child,
    stdin: Option<ChildStdin>,
    responses: Receiver<Result<Response, ProtocolError>>,
    /// Cuándo terminó el último pedido (o cuándo arrancó): el motor se cierra solo 30 s después.
    pub last_used: Instant,
}

impl Session {
    /// Lanza el motor, lo mete en el Job Object y espera su saludo. `idle` es el tiempo de
    /// inactividad tras el cual el motor termina solo.
    pub fn start(
        files: &EngineFiles,
        idle: Duration,
        start_timeout: Duration,
        job: Option<&Job>,
    ) -> Result<Self, ExchangeError> {
        let mut command = Command::new(&files.exe);
        command
            .arg("--models")
            .arg(&files.models)
            .arg("--idle-ms")
            .arg(idle.as_millis().to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // Nadie lee la salida de errores y una tubería llena bloquearía al motor.
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW);
        let mut child =
            spawn_quiet(&mut command).map_err(|error| ExchangeError::Spawn(error.to_string()))?;
        if let Some(job) = job
            && let Err(error) = job.assign(&child)
        {
            // Sin Job Object queda el cierre por la entrada estándar: no es motivo para fallar.
            tracing::warn!("no se pudo meter el motor de PaddleOCR en el Job Object: {error}");
        }
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(ExchangeError::Spawn("el proceso no abrió sus pipes".into()));
        };

        let (sender, responses) = mpsc::channel();
        let reader = thread::Builder::new()
            .name("nawisimi-ocr-reader".into())
            .spawn(move || {
                let mut stdout = BufReader::new(stdout);
                loop {
                    match read_response(&mut stdout) {
                        Ok(Some(response)) => {
                            if sender.send(Ok(response)).is_err() {
                                break;
                            }
                        }
                        // El motor cerró su salida: el canal se cierra y quien espera lo nota.
                        Ok(None) => break,
                        Err(error) => {
                            let _ = sender.send(Err(error));
                            break;
                        }
                    }
                }
            });
        // Con `child` ya dentro de `session`, cualquier salida de aquí en adelante lo mata al soltarla.
        let session = Self {
            child,
            stdin: Some(stdin),
            responses,
            last_used: Instant::now(),
        };
        if let Err(error) = reader {
            return Err(ExchangeError::Spawn(error.to_string()));
        }

        match session.responses.recv_timeout(start_timeout) {
            Ok(Ok(Response::Hello { protocol, .. })) if protocol == PROTOCOL_VERSION => Ok(session),
            Ok(Ok(Response::Hello { protocol, .. })) => Err(ExchangeError::WrongVersion(protocol)),
            Ok(Ok(Response::Error(error))) => Err(ExchangeError::Engine(error)),
            Ok(Ok(Response::Lines(_))) => {
                Err(ExchangeError::Protocol("líneas antes del saludo".into()))
            }
            Ok(Err(error)) => Err(ExchangeError::Protocol(error.to_string())),
            Err(RecvTimeoutError::Timeout) => Err(ExchangeError::Timeout),
            Err(RecvTimeoutError::Disconnected) => Err(ExchangeError::Lost),
        }
    }

    /// Envía la imagen y espera las líneas. `timeout` cubre las dos cosas juntas: escribir el pedido
    /// y esperar la respuesta.
    pub fn request(
        &mut self,
        image: &OcrImage,
        timeout: Duration,
    ) -> Result<Vec<Line>, ExchangeError> {
        let deadline = Instant::now() + timeout;
        let Some(stdin) = self.stdin.as_mut() else {
            return Err(ExchangeError::Lost);
        };
        let child = &mut self.child;
        let (written, timed_out) = thread::scope(|scope| {
            let (done, finished) = mpsc::channel::<()>();
            let writer = scope.spawn(move || {
                let result = write_recognize(stdin, image.width(), image.height(), image.bgra());
                let _ = done.send(());
                result
            });
            let timed_out = matches!(
                finished.recv_timeout(timeout),
                Err(RecvTimeoutError::Timeout)
            );
            if timed_out {
                // Matar al motor rompe la tubería: la escritura falla y el hilo termina.
                let _ = child.kill();
            }
            (writer.join(), timed_out)
        });
        if timed_out {
            return Err(ExchangeError::Timeout);
        }
        match written {
            Ok(Ok(())) => {}
            // Tubería rota: el motor ya no está (por ejemplo, terminó por inactividad justo ahora).
            Ok(Err(ProtocolError::Io(_))) => return Err(ExchangeError::Lost),
            Ok(Err(other)) => return Err(ExchangeError::Protocol(other.to_string())),
            Err(_) => {
                return Err(ExchangeError::Protocol(
                    "el hilo de escritura terminó con un pánico".into(),
                ));
            }
        }
        match self
            .responses
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            Ok(Ok(Response::Lines(lines))) => Ok(lines),
            Ok(Ok(Response::Error(error))) => Err(ExchangeError::Engine(error)),
            Ok(Ok(Response::Hello { .. })) => Err(ExchangeError::Protocol(
                "saludo en medio de un pedido".into(),
            )),
            Ok(Err(error)) => Err(ExchangeError::Protocol(error.to_string())),
            Err(RecvTimeoutError::Timeout) => Err(ExchangeError::Timeout),
            Err(RecvTimeoutError::Disconnected) => Err(ExchangeError::Lost),
        }
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }
}

impl Drop for Session {
    /// Cierra la entrada y mata al proceso. El motor no guarda nada que perder, y matarlo (en vez
    /// de esperar a que vea el cierre) libera su memoria ya.
    fn drop(&mut self) {
        drop(self.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
