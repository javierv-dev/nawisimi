//! Instancia única: una segunda copia de la app no arranca y le pide a la primera que muestre su
//! ventana.
//!
//! Cómo funciona:
//! - Cada copia crea un mutex con nombre (`Local\<nombre>`). Si ya existía (`ERROR_ALREADY_EXISTS`),
//!   hay otra copia corriendo. `Local\` limita el nombre a la sesión del usuario: dos usuarios con
//!   sesión abierta pueden tener cada uno su copia.
//! - Para avisar se usa un evento con nombre (`Local\<nombre>-show`). La segunda copia lo activa y
//!   termina; la primera lo espera en un hilo propio y llama a su `on_activate`. Se eligió un
//!   evento y no un mensaje a la ventana porque no depende de que la ventana ya exista ni de
//!   conocer su HWND.
//! - Las dos copias crean el evento con `CreateEventW`, que abre el existente si ya está, y lo hacen
//!   **antes** de crear el mutex. Así el ganador del mutex ya tiene abierto el evento cuando la
//!   segunda copia lo activa: el evento sigue vivo (un evento sin handles abiertos desaparece,
//!   y con él el aviso) y la primera lo recibe en cuanto empiece a escuchar. Si el evento se creara
//!   después del mutex, una segunda copia rápida podría activarlo y salir antes de que la primera
//!   lo creara, y el aviso se perdería.
//! - Si la primera copia corre elevada (como administrador), sus objetos no admiten a una copia
//!   normal: `CreateEventW` o `CreateMutexW` fallan con `ERROR_ACCESS_DENIED`. Se toma como
//!   "ya hay otra copia" (aunque no se le pueda avisar) en vez de arrancar una segunda.
#![allow(unsafe_code)]

use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0,
};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, INFINITE, SetEvent, WaitForMultipleObjects,
};
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
use windows::core::{HSTRING, PCWSTR};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SingleInstanceError(String);

impl fmt::Display for SingleInstanceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "no se pudo comprobar la instancia única: {}", self.0)
    }
}

impl std::error::Error for SingleInstanceError {}

impl From<windows::core::Error> for SingleInstanceError {
    fn from(error: windows::core::Error) -> Self {
        Self(error.message())
    }
}

/// Resultado de `SingleInstance::acquire`.
pub enum Acquired {
    /// Esta es la primera copia. Hay que conservar el valor mientras la app viva.
    First(SingleInstance),
    /// Ya había otra copia y se le avisó. La app debe terminar.
    AlreadyRunning,
}

/// La marca de "esta es la primera copia". Al soltarse, libera el nombre y detiene la escucha.
pub struct SingleInstance {
    // Solo importa que el handle siga abierto: el mutex existe mientras alguien lo tenga.
    _mutex: OwnedHandle,
    show_event: Arc<OwnedHandle>,
    listener: Option<Listener>,
}

struct Listener {
    stop: Arc<OwnedHandle>,
    thread: JoinHandle<()>,
}

impl SingleInstance {
    /// Intenta ser la primera copia de la app `name` (sin barras invertidas). Si ya hay otra, le
    /// avisa para que muestre su ventana y devuelve `AlreadyRunning`.
    pub fn acquire(name: &str) -> Result<Acquired, SingleInstanceError> {
        if name.is_empty() || name.contains('\\') {
            return Err(SingleInstanceError(format!(
                "el nombre {name:?} no es válido"
            )));
        }
        let mutex_name = HSTRING::from(format!("Local\\{name}"));
        let event_name = HSTRING::from(format!("Local\\{name}-show"));

        // El evento va primero (ver la explicación del módulo).
        // SAFETY: el nombre es un HSTRING válido (terminado en 0) que vive durante la llamada; sin
        // atributos de seguridad (None), evento de reinicio automático y apagado al crearse.
        let event = match unsafe { CreateEventW(None, false, false, &event_name) } {
            Ok(event) => Arc::new(OwnedHandle(event)),
            // Existe y es de una copia elevada: no se puede avisarle, pero hay otra copia.
            Err(error) if is_access_denied(&error) => return Ok(Acquired::AlreadyRunning),
            Err(error) => return Err(error.into()),
        };

        // SAFETY: ídem.
        let mutex = unsafe { CreateMutexW(None, false, &mutex_name) };
        // Se lee enseguida: el siguiente llamado a Win32 podría cambiar el último error.
        // SAFETY: GetLastError solo lee el último error de este hilo.
        let already_running = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        let mutex = match mutex {
            Ok(mutex) => OwnedHandle(mutex),
            Err(error) if is_access_denied(&error) => {
                notify_first_copy(&event)?;
                return Ok(Acquired::AlreadyRunning);
            }
            Err(error) => return Err(error.into()),
        };

        if already_running {
            notify_first_copy(&event)?;
            return Ok(Acquired::AlreadyRunning);
        }
        Ok(Acquired::First(Self {
            _mutex: mutex,
            show_event: event,
            listener: None,
        }))
    }

    /// Llama a `callback` cada vez que otra copia intenta arrancar. Corre en un hilo propio: si
    /// toca la interfaz, debe pasar el aviso al hilo de la UI (por ejemplo, con
    /// `slint::invoke_from_event_loop`). Un aviso que llegó antes de llamar a este método se
    /// entrega de inmediato. Llamarlo otra vez reemplaza el `callback` anterior.
    pub fn on_activate(
        &mut self,
        callback: impl Fn() + Send + 'static,
    ) -> Result<(), SingleInstanceError> {
        self.stop_listener();
        // SAFETY: evento sin nombre y sin atributos; manual (hay que apagarlo a mano), apagado.
        let stop = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }?;
        let stop = Arc::new(OwnedHandle(stop));

        let show = self.show_event.clone();
        let stop_for_thread = stop.clone();
        let thread = thread::Builder::new()
            .name("nawisimi-single-instance".into())
            .spawn(move || listen(&show, &stop_for_thread, &callback))
            .map_err(|error| SingleInstanceError(error.to_string()))?;
        self.listener = Some(Listener { stop, thread });
        Ok(())
    }

    fn stop_listener(&mut self) {
        if let Some(listener) = self.listener.take() {
            // SAFETY: `stop` es un handle de evento válido mientras exista el `Arc`.
            let signaled = unsafe { SetEvent(listener.stop.0) };
            // Si no se pudo avisar, esperar al hilo lo colgaría para siempre: se deja suelto.
            if signaled.is_ok() {
                let _ = listener.thread.join();
            }
        }
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        self.stop_listener();
    }
}

fn is_access_denied(error: &windows::core::Error) -> bool {
    error.code() == ERROR_ACCESS_DENIED.to_hresult()
}

/// Activa el evento de la primera copia para que muestre su ventana.
fn notify_first_copy(show_event: &OwnedHandle) -> Result<(), SingleInstanceError> {
    // La segunda copia es la que el usuario acaba de lanzar, así que Windows le deja ceder el
    // primer plano. Sin esto, la ventana de la primera copia parpadearía en la barra de tareas en
    // vez de mostrarse al frente. Si falla, solo se pierde ese detalle.
    // SAFETY: no recibe punteros.
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    // SAFETY: `show_event` es un handle de evento válido, abierto por quien llama.
    unsafe { SetEvent(show_event.0) }?;
    Ok(())
}

/// Espera el evento de aviso hasta que se active el de detención.
fn listen(show: &OwnedHandle, stop: &OwnedHandle, callback: &dyn Fn()) {
    let handles = [show.0, stop.0];
    loop {
        // SAFETY: los dos handles son eventos válidos: los hilos que los comparten tienen un
        // `Arc` y no se cierran hasta que este hilo termina.
        let wait = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
        if wait != WAIT_OBJECT_0 {
            // El evento de detención (WAIT_OBJECT_0 + 1) o un fallo: no hay nada más que esperar.
            return;
        }
        // Un fallo del `callback` no debe dejar la app sin escuchar.
        let _ = catch_unwind(AssertUnwindSafe(callback));
    }
}

/// Handle del kernel que se cierra al soltarse.
struct OwnedHandle(HANDLE);

// SAFETY: los handles del kernel (mutex, evento) se pueden usar y cerrar desde cualquier hilo.
unsafe impl Send for OwnedHandle {}
// SAFETY: ídem; las funciones de espera y SetEvent son seguras entre hilos.
unsafe impl Sync for OwnedHandle {}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: el handle se obtuvo de Create*W y solo se cierra aquí, una vez.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;

    /// Nombre único por prueba y por proceso: las pruebas corren en paralelo y no deben chocar con
    /// la app real (`nawisimi`).
    fn test_name(test: &str) -> String {
        format!("nawisimi-test-{}-{test}", std::process::id())
    }

    fn first(name: &str) -> SingleInstance {
        match SingleInstance::acquire(name) {
            Ok(Acquired::First(instance)) => instance,
            _ => panic!("debía ser la primera copia"),
        }
    }

    #[test]
    fn second_acquire_is_rejected_until_the_first_is_dropped() {
        let name = test_name("second");
        let instance = first(&name);
        assert!(matches!(
            SingleInstance::acquire(&name),
            Ok(Acquired::AlreadyRunning)
        ));
        assert!(matches!(
            SingleInstance::acquire(&name),
            Ok(Acquired::AlreadyRunning)
        ));
        drop(instance);
        // Al soltarse la primera, el nombre queda libre.
        let _again = first(&name);
    }

    #[test]
    fn different_names_do_not_collide() {
        let _a = first(&test_name("a"));
        let _b = first(&test_name("b"));
    }

    /// Simula una primera copia elevada: un mutex con nombre cuya DACL está vacía (nadie puede
    /// abrirlo). La segunda copia recibe `ERROR_ACCESS_DENIED` y debe tomarlo como "ya hay otra".
    #[test]
    fn a_mutex_that_denies_access_counts_as_another_copy() {
        use windows::Win32::Security::{
            ACL_REVISION, InitializeAcl, InitializeSecurityDescriptor, PSECURITY_DESCRIPTOR,
            SECURITY_ATTRIBUTES, SetSecurityDescriptorDacl,
        };

        let name = test_name("denied");
        // `u64` da la alineación de 8 bytes que piden estas estructuras; sobra tamaño para una ACL
        // vacía (8 bytes) y para un descriptor de seguridad (40 bytes como máximo).
        let mut acl = [0u64; 1];
        let mut descriptor = [0u64; 8];
        // SAFETY: los búferes son locales, alineados y de tamaño suficiente; el mutex se crea con
        // atributos que solo se leen durante la llamada, y su handle se cierra al salir.
        let _foreign = unsafe {
            InitializeAcl(
                acl.as_mut_ptr().cast(),
                size_of_val(&acl) as u32,
                ACL_REVISION,
            )
            .expect("ACL");
            let descriptor = PSECURITY_DESCRIPTOR(descriptor.as_mut_ptr().cast());
            // Revisión 1 (SECURITY_DESCRIPTOR_REVISION).
            InitializeSecurityDescriptor(descriptor, 1).expect("descriptor");
            SetSecurityDescriptorDacl(descriptor, true, Some(acl.as_ptr().cast()), false)
                .expect("DACL");
            let attributes = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor.0,
                bInheritHandle: false.into(),
            };
            let mutex = CreateMutexW(
                Some(&attributes),
                false,
                &HSTRING::from(format!("Local\\{name}")),
            )
            .expect("mutex ajeno");
            OwnedHandle(mutex)
        };
        assert!(matches!(
            SingleInstance::acquire(&name),
            Ok(Acquired::AlreadyRunning)
        ));
    }

    #[test]
    fn rejects_invalid_names() {
        assert!(SingleInstance::acquire("").is_err());
        assert!(SingleInstance::acquire("Global\\x").is_err());
    }

    #[test]
    fn second_copy_wakes_the_first() {
        let name = test_name("wake");
        let mut instance = first(&name);
        let (tx, rx) = mpsc::channel();
        assert!(
            instance
                .on_activate(move || {
                    let _ = tx.send(());
                })
                .is_ok()
        );
        assert!(matches!(
            SingleInstance::acquire(&name),
            Ok(Acquired::AlreadyRunning)
        ));
        assert!(rx.recv_timeout(Duration::from_secs(5)).is_ok());
        // Un solo aviso por intento.
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
    }

    #[test]
    fn notice_sent_before_listening_is_delivered_later() {
        let name = test_name("early");
        let mut instance = first(&name);
        assert!(matches!(
            SingleInstance::acquire(&name),
            Ok(Acquired::AlreadyRunning)
        ));
        let (tx, rx) = mpsc::channel();
        assert!(
            instance
                .on_activate(move || {
                    let _ = tx.send(());
                })
                .is_ok()
        );
        assert!(rx.recv_timeout(Duration::from_secs(5)).is_ok());
    }

    #[test]
    fn dropping_stops_the_listener_and_a_panic_does_not_kill_it() {
        let name = test_name("panic");
        let mut instance = first(&name);
        let (tx, rx) = mpsc::channel();
        assert!(
            instance
                .on_activate(move || {
                    let _ = tx.send(());
                    panic!("fallo de prueba");
                })
                .is_ok()
        );
        for _ in 0..2 {
            assert!(matches!(
                SingleInstance::acquire(&name),
                Ok(Acquired::AlreadyRunning)
            ));
            assert!(rx.recv_timeout(Duration::from_secs(5)).is_ok());
        }
        // Si el hilo no se detuviera, `drop` se quedaría esperando y la prueba no terminaría.
        drop(instance);
    }
}
