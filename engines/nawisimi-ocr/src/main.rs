//! `nawisimi-ocr.exe`: el motor PaddleOCR de nawisimi. Un proceso aparte que lee pedidos por la
//! entrada estándar y responde por la salida estándar (formato en `nawisimi-ocr-protocol`).
//!
//! Vive aparte por tres razones (decisión 0011): ONNX Runtime usa la CRT dinámica y nawisimi la
//! estática; la memoria que ONNX Runtime reserva solo vuelve al sistema al terminar el proceso, y
//! un procesador sin AVX2 mata al proceso que carga ONNX Runtime. Por eso el motor **termina solo**
//! cuando pasa `ENGINE_IDLE_TIMEOUT` sin pedidos o cuando nawisimi cierra su entrada.
//!
//! La salida estándar es solo del protocolo: nada aquí usa `println!`. Los errores van como
//! mensajes `Error`; lo que escriban las bibliotecas por la salida de errores no importa (nawisimi
//! no la lee).

mod image_prep;
mod layout;
mod recognizer;

use std::io::{self, BufWriter, Write};
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use nawisimi_ocr_protocol::{
    ENGINE_IDLE_TIMEOUT, EngineError, ErrorCode, MODEL_FILES, PROTOCOL_VERSION, ProtocolError,
    Request, Response, read_request, write_response,
};

use crate::recognizer::Recognizer;

const USAGE: &str = "uso: nawisimi-ocr --models <carpeta> [--idle-ms <milisegundos>]\n       nawisimi-ocr --version";

/// Lo que se pidió en la línea de comandos.
#[derive(Debug, PartialEq, Eq)]
enum Command {
    Version,
    Serve { models: PathBuf, idle: Duration },
}

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Command, String> {
    let mut args = args.into_iter();
    let mut models = None;
    let mut idle = ENGINE_IDLE_TIMEOUT;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--version" => return Ok(Command::Version),
            "--models" => {
                models = Some(PathBuf::from(
                    args.next().ok_or("--models necesita una carpeta")?,
                ));
            }
            // Solo para probar el cierre por inactividad sin esperar 30 s.
            "--idle-ms" => {
                let millis = args
                    .next()
                    .and_then(|value| value.parse::<u64>().ok())
                    .ok_or("--idle-ms necesita un número")?;
                idle = Duration::from_millis(millis);
            }
            other => return Err(format!("argumento desconocido: {other}")),
        }
    }
    let models = models.ok_or("falta --models")?;
    Ok(Command::Serve { models, idle })
}

fn main() -> ExitCode {
    match parse_args(std::env::args().skip(1)) {
        Ok(Command::Version) => {
            // No es el protocolo: solo para comprobar a mano que el ejecutable arranca.
            println!(
                "nawisimi-ocr {} (protocolo {PROTOCOL_VERSION})",
                env!("CARGO_PKG_VERSION")
            );
            ExitCode::SUCCESS
        }
        Ok(Command::Serve { models, idle }) => serve(&models, idle),
        Err(message) => {
            eprintln!("{message}\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// ¿Tiene el procesador AVX2? ONNX Runtime lo exige; sin él, cargarlo termina el proceso con una
/// instrucción ilegal, y esa caída no deja ningún mensaje.
fn has_avx2() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        std::arch::is_x86_feature_detected!("avx2")
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        false
    }
}

/// El primer archivo de `models` que falta.
fn missing_model(models: &Path) -> Option<&'static str> {
    MODEL_FILES
        .into_iter()
        .find(|name| !models.join(name).is_file())
}

/// Lo que el motor comprueba antes de cargar nada: AVX2 y los archivos de los modelos. `has_avx2` se
/// recibe para poder probar el caso sin AVX2 en una máquina que sí lo tiene.
fn startup_error(has_avx2: bool, models: &Path) -> Option<EngineError> {
    if !has_avx2 {
        return Some(EngineError::new(
            ErrorCode::NoAvx2,
            "el procesador no tiene AVX2, que ONNX Runtime necesita",
        ));
    }
    missing_model(models).map(|name| EngineError::new(ErrorCode::ModelMissing, name))
}

/// Envía una respuesta; `false` si nawisimi ya no escucha (cerró la salida).
fn send(out: &mut impl Write, response: &Response) -> bool {
    write_response(out, response).is_ok()
}

fn serve(models: &Path, idle: Duration) -> ExitCode {
    let mut out = BufWriter::new(io::stdout().lock());

    // Antes de tocar ONNX Runtime: AVX2 y archivos. Con el error tipado nawisimi sabe qué decirle al
    // usuario y no vuelve a lanzar un proceso que no puede funcionar.
    if let Some(error) = startup_error(has_avx2(), models) {
        send(&mut out, &Response::Error(error));
        return ExitCode::FAILURE;
    }
    let hello = Response::Hello {
        protocol: PROTOCOL_VERSION,
        engine_version: env!("CARGO_PKG_VERSION").to_owned(),
    };
    if !send(&mut out, &hello) {
        return ExitCode::SUCCESS;
    }

    // Un hilo lee la entrada para que el principal pueda esperar con tiempo límite: ahí se decide
    // terminar por inactividad. Cuando nawisimi cierra la entrada el hilo termina y el canal se cierra.
    let (sender, receiver) = mpsc::channel::<Result<Request, ProtocolError>>();
    thread::spawn(move || {
        let mut input = io::stdin().lock();
        loop {
            match read_request(&mut input) {
                Ok(Some(request)) => {
                    if sender.send(Ok(request)).is_err() {
                        break;
                    }
                }
                Ok(None) => break,
                Err(error) => {
                    let _ = sender.send(Err(error));
                    break;
                }
            }
        }
    });

    // Los modelos se cargan con el primer pedido, no al arrancar: así `Hello` sale al instante.
    let mut recognizer: Option<Recognizer> = None;
    loop {
        match receiver.recv_timeout(idle) {
            Ok(Ok(Request::Recognize {
                width,
                height,
                bgra,
            })) => {
                let (response, poisoned) = recognize(&mut recognizer, models, width, height, &bgra);
                drop(bgra);
                if !send(&mut out, &response) || poisoned {
                    return if poisoned {
                        ExitCode::FAILURE
                    } else {
                        ExitCode::SUCCESS
                    };
                }
            }
            Ok(Err(error)) => {
                send(
                    &mut out,
                    &Response::Error(EngineError::new(ErrorCode::BadRequest, error.to_string())),
                );
                return ExitCode::FAILURE;
            }
            // Sin pedidos durante `idle`, o nawisimi cerró la entrada: termina, y con el proceso la
            // memoria de ONNX Runtime vuelve al sistema.
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                return ExitCode::SUCCESS;
            }
        }
    }
}

/// Atiende un pedido. El segundo valor es `true` si el reconocimiento entró en pánico: se responde
/// el error y el motor termina, porque ONNX Runtime pudo quedar en un estado dudoso.
fn recognize(
    recognizer: &mut Option<Recognizer>,
    models: &Path,
    width: u32,
    height: u32,
    bgra: &[u8],
) -> (Response, bool) {
    let result = panic::catch_unwind(AssertUnwindSafe(|| {
        if recognizer.is_none() {
            *recognizer = Some(Recognizer::load(models)?);
        }
        match recognizer {
            Some(recognizer) => recognizer.recognize(width, height, bgra),
            None => Err("los modelos no están cargados".to_owned()),
        }
    }));
    match result {
        Ok(Ok(lines)) => (Response::Lines(lines), false),
        Ok(Err(message)) => (
            Response::Error(EngineError::new(ErrorCode::Runtime, message)),
            false,
        ),
        Err(_) => (
            Response::Error(EngineError::new(
                ErrorCode::Runtime,
                "el reconocimiento terminó con un pánico",
            )),
            true,
        ),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|arg| (*arg).to_owned()).collect()
    }

    #[test]
    fn reads_the_models_folder_and_the_default_idle_time() {
        assert_eq!(
            parse_args(args(&["--models", "C:\\app\\models"])),
            Ok(Command::Serve {
                models: PathBuf::from("C:\\app\\models"),
                idle: ENGINE_IDLE_TIMEOUT
            })
        );
    }

    #[test]
    fn the_idle_time_can_be_shortened_for_tests() {
        assert_eq!(
            parse_args(args(&["--idle-ms", "1500", "--models", "m"])),
            Ok(Command::Serve {
                models: PathBuf::from("m"),
                idle: Duration::from_millis(1500)
            })
        );
    }

    #[test]
    fn rejects_missing_or_unknown_arguments() {
        assert!(parse_args(args(&[])).is_err());
        assert!(parse_args(args(&["--models"])).is_err());
        assert!(parse_args(args(&["--models", "m", "--idle-ms", "x"])).is_err());
        assert!(parse_args(args(&["--models", "m", "--otra"])).is_err());
        assert_eq!(parse_args(args(&["--version"])), Ok(Command::Version));
    }

    #[test]
    fn no_avx2_is_reported_before_anything_else() {
        let error = startup_error(false, Path::new("no-existe")).unwrap();
        assert_eq!(error.code, ErrorCode::NoAvx2);
    }

    #[test]
    fn a_missing_model_names_the_file() {
        let dir = tempdir();
        // La carpeta existe pero está vacía: falta el primero de la lista.
        let error = startup_error(true, &dir).unwrap();
        assert_eq!(error.code, ErrorCode::ModelMissing);
        assert_eq!(error.message, MODEL_FILES[0]);
        // Con dos de los tres, el mensaje nombra el que falta.
        for name in &MODEL_FILES[..2] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        let error = startup_error(true, &dir).unwrap();
        assert_eq!(error.message, MODEL_FILES[2]);
        std::fs::write(dir.join(MODEL_FILES[2]), b"x").unwrap();
        assert!(startup_error(true, &dir).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Carpeta temporal única junto al ejecutable de la prueba: queda dentro de la carpeta de
    /// compilación que se esté usando (`CARGO_TARGET_DIR` o la de `.cargo/config.toml`), no en una
    /// ruta fija ni fuera del repositorio. El motor no usa `tempfile` para no sumar dependencias.
    fn tempdir() -> PathBuf {
        let exe = std::env::current_exe().unwrap();
        let name =
            format!("{}-{:?}", std::process::id(), thread::current().id()).replace(['(', ')'], "");
        let dir = exe.parent().unwrap().join("test-tmp").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
