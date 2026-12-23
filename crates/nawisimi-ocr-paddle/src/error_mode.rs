//! Que el motor, si no puede arrancar, no abra cuadros de diálogo de Windows.
//!
//! Un proceso hereda el modo de errores de su padre. Con `SEM_FAILCRITICALERRORS` el cargador no
//! muestra «no se encontró X.dll», y con `SEM_NOGPFAULTERRORBOX` tampoco el cuadro de una caída
//! nativa: la falla llega a nawisimi como un proceso que termina sin saludar, que es lo que sabe
//! tratar. El modo se cambia solo mientras se lanza el proceso y se restaura después, para no tocar
//! a nawisimi.
#![allow(unsafe_code)]

use std::io;
use std::process::{Child, Command};

use windows::Win32::System::Diagnostics::Debug::{
    GetErrorMode, SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SetErrorMode, THREAD_ERROR_MODE,
};

/// Ejecuta `action` con el modo de errores del proceso sin cuadros de diálogo y lo restaura al
/// terminar.
fn with_quiet_errors<T>(action: impl FnOnce() -> T) -> T {
    // SAFETY: solo lee y cambia el modo de errores del proceso; no toca memoria.
    let previous = unsafe { GetErrorMode() };
    let quiet = previous | SEM_FAILCRITICALERRORS.0 | SEM_NOGPFAULTERRORBOX.0;
    // SAFETY: ídem.
    unsafe { SetErrorMode(THREAD_ERROR_MODE(quiet)) };
    let result = action();
    // SAFETY: ídem.
    unsafe { SetErrorMode(THREAD_ERROR_MODE(previous)) };
    result
}

/// `command.spawn()` con el hijo sin cuadros de diálogo de Windows.
pub fn spawn_quiet(command: &mut Command) -> io::Result<Child> {
    with_quiet_errors(|| command.spawn())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// El modo es del proceso entero: esta es la única prueba de este binario que lo toca.
    #[test]
    fn the_mode_is_quiet_inside_and_restored_after() {
        let flags = SEM_FAILCRITICALERRORS.0 | SEM_NOGPFAULTERRORBOX.0;
        // SAFETY: ver `with_quiet_errors`.
        let before = unsafe {
            SetErrorMode(THREAD_ERROR_MODE(0));
            GetErrorMode()
        };
        assert_eq!(before & flags, 0);

        let inside = with_quiet_errors(|| unsafe { GetErrorMode() });
        assert_eq!(inside & flags, flags);
        // SAFETY: ver `with_quiet_errors`.
        assert_eq!(unsafe { GetErrorMode() }, before);

        // Los bits que ya había se conservan.
        let extra = 0x8000; // SEM_NOOPENFILEERRORBOX
        // SAFETY: ver `with_quiet_errors`.
        unsafe { SetErrorMode(THREAD_ERROR_MODE(extra)) };
        let inside = with_quiet_errors(|| unsafe { GetErrorMode() });
        assert_eq!(inside, extra | flags);
        // SAFETY: ver `with_quiet_errors`.
        unsafe { SetErrorMode(THREAD_ERROR_MODE(0)) };
    }
}
