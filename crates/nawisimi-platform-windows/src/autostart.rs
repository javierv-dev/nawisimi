//! Arranque con la sesión de Windows (decisión 0013): un valor en la clave `Run` del usuario, que
//! no pide permisos de administrador. El registro es la única fuente de verdad, porque el usuario
//! también puede cambiarlo desde el Administrador de tareas.
//!
//! En la edición de Microsoft Store se usa la tarea de inicio del paquete (decisión 0015): ahí
//! Windows guarda lo que se escribe en `HKCU` en una copia privada y la clave `Run` no tendría efecto.

#![allow(unsafe_code)]

use std::io;
use std::path::Path;
use std::thread;

use windows::ApplicationModel::{StartupTask, StartupTaskState};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, WIN32_ERROR};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW,
    RegSetKeyValueW,
};
use windows::core::HSTRING;

use crate::package::is_packaged;

/// El `TaskId` de `packaging/msix/Package.appxmanifest`.
const TASK_ID: &str = "nawisimi";
const VALUE_NAME: &str = "nawisimi";

/// ¿Windows abre este ejecutable al iniciar sesión? `false` si la entrada es de otra copia o si el
/// usuario la desactivó en el Administrador de tareas.
pub fn is_enabled() -> bool {
    if is_packaged() {
        return with_startup_task(|task| task.State()).is_ok_and(is_on);
    }
    std::env::current_exe().is_ok_and(|exe| Entry::system().is_enabled(&exe))
}

/// Activa o desactiva el arranque de este ejecutable. El error es `PermissionDenied` si Windows no
/// deja activarlo porque el usuario (o una directiva) lo desactivó; solo pasa en la edición de la
/// Store: ahí únicamente el usuario puede quitar ese bloqueo.
pub fn set_enabled(on: bool) -> io::Result<()> {
    if is_packaged() {
        return if on {
            check_enabled(with_startup_task(|task| task.RequestEnableAsync()?.join())?)
        } else {
            with_startup_task(|task| task.Disable())
        };
    }
    let exe = std::env::current_exe()?;
    if on {
        Entry::system().enable(&exe)
    } else {
        Entry::system().disable(&exe)
    }
}

/// Usa la tarea de inicio del paquete en un hilo propio: esperar a WinRT en el de la interfaz, que
/// es un apartamento STA, puede bloquearlo.
fn with_startup_task<T: Send + 'static>(
    action: impl FnOnce(&StartupTask) -> windows::core::Result<T> + Send + 'static,
) -> io::Result<T> {
    thread::spawn(move || {
        let task = StartupTask::GetAsync(&HSTRING::from(TASK_ID))?.join()?;
        action(&task)
    })
    .join()
    .map_err(|_| io::Error::other("falló la tarea de inicio"))?
    .map_err(io::Error::other)
}

fn is_on(state: StartupTaskState) -> bool {
    state == StartupTaskState::Enabled || state == StartupTaskState::EnabledByPolicy
}

/// Windows no falla si el usuario bloqueó la tarea: responde con el estado en que quedó.
fn check_enabled(state: StartupTaskState) -> io::Result<()> {
    if is_on(state) {
        Ok(())
    } else {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

/// Las claves van aparte para que las pruebas no toquen el arranque real del equipo.
struct Entry {
    run_key: HSTRING,
    /// Donde el Administrador de tareas anota lo que el usuario desactivó.
    approved_key: HSTRING,
}

impl Entry {
    fn system() -> Self {
        Self::under(r"Software\Microsoft\Windows\CurrentVersion")
    }

    fn under(root: &str) -> Self {
        Self {
            run_key: format!(r"{root}\Run").into(),
            approved_key: format!(r"{root}\Explorer\StartupApproved\Run").into(),
        }
    }

    fn is_enabled(&self, exe: &Path) -> bool {
        self.points_to(exe) && !self.is_blocked()
    }

    fn enable(&self, exe: &Path) -> io::Result<()> {
        let data = wide(&command(exe));
        let bytes = u32::try_from(size_of_val(data.as_slice())).map_err(io::Error::other)?;
        // SAFETY: `data` vive durante la llamada, termina en NUL y `bytes` es su tamaño exacto.
        check(unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                &self.run_key,
                &HSTRING::from(VALUE_NAME),
                REG_SZ.0,
                Some(data.as_ptr().cast()),
                bytes,
            )
        })?;
        // Sin esto seguiría desactivada para quien la apagó antes en el Administrador de tareas.
        delete_value(&self.approved_key)
    }

    /// No borra la entrada de otra copia (la instalada, si esta es de desarrollo).
    fn disable(&self, exe: &Path) -> io::Result<()> {
        if !self.points_to(exe) {
            return Ok(());
        }
        delete_value(&self.run_key)?;
        delete_value(&self.approved_key)
    }

    fn points_to(&self, exe: &Path) -> bool {
        // 32767 es el largo máximo de una ruta en Windows; `RegGetValueW` falla si no cabe.
        let mut buffer = vec![0u16; 32_770];
        let mut size = u32::try_from(size_of_val(buffer.as_slice())).unwrap_or(u32::MAX);
        // SAFETY: `buffer` y `size` viven durante la llamada y `size` es el tamaño del búfer.
        let result = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                &self.run_key,
                &HSTRING::from(VALUE_NAME),
                RRF_RT_REG_SZ,
                None,
                Some(buffer.as_mut_ptr().cast()),
                Some(&raw mut size),
            )
        };
        if result.is_err() {
            return false;
        }
        let end = buffer.iter().position(|unit| *unit == 0);
        let saved = String::from_utf16_lossy(&buffer[..end.unwrap_or(buffer.len())]);
        saved.to_lowercase() == command(exe).to_lowercase()
    }

    /// El primer byte es impar si el usuario desactivó la entrada; sin valor, está permitida.
    fn is_blocked(&self) -> bool {
        let mut data = [0u8; 64];
        let mut size = data.len() as u32;
        // SAFETY: `data` y `size` viven durante la llamada y `size` es el tamaño del búfer.
        let result = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                &self.approved_key,
                &HSTRING::from(VALUE_NAME),
                RRF_RT_REG_BINARY,
                None,
                Some(data.as_mut_ptr().cast()),
                Some(&raw mut size),
            )
        };
        result.is_ok() && size > 0 && data[0] & 1 == 1
    }
}

/// Entre comillas: la ruta puede tener espacios.
fn command(exe: &Path) -> String {
    format!("\"{}\"", exe.display())
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Que el valor no exista no es un error: ya está como se pide.
fn delete_value(key: &HSTRING) -> io::Result<()> {
    // SAFETY: los textos viven durante la llamada y terminan en NUL.
    let result = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key, &HSTRING::from(VALUE_NAME)) };
    if result == ERROR_FILE_NOT_FOUND || result == ERROR_PATH_NOT_FOUND {
        return Ok(());
    }
    check(result)
}

fn check(result: WIN32_ERROR) -> io::Result<()> {
    result.ok().map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use windows::Win32::System::Registry::{REG_BINARY, RegDeleteTreeW};

    use super::*;

    /// Claves propias de la prueba, que se borran al terminar aunque falle.
    struct TestKeys(String);

    impl TestKeys {
        fn new(name: &str) -> Self {
            Self(format!(
                r"Software\nawisimi-test-{name}-{}",
                std::process::id()
            ))
        }
    }

    impl Drop for TestKeys {
        fn drop(&mut self) {
            // SAFETY: borra solo la clave que creó esta prueba.
            let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(self.0.as_str())) };
        }
    }

    fn set_approved(entry: &Entry, first: u8) {
        let mut data = [0u8; 12];
        data[0] = first;
        // SAFETY: `data` vive durante la llamada y se pasa su tamaño exacto.
        check(unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                &entry.approved_key,
                &HSTRING::from(VALUE_NAME),
                REG_BINARY.0,
                Some(data.as_ptr().cast()),
                data.len() as u32,
            )
        })
        .unwrap();
    }

    #[test]
    fn a_startup_task_blocked_by_the_user_is_reported() {
        for state in [StartupTaskState::Enabled, StartupTaskState::EnabledByPolicy] {
            assert!(is_on(state));
            check_enabled(state).unwrap();
        }
        for state in [
            StartupTaskState::Disabled,
            StartupTaskState::DisabledByUser,
            StartupTaskState::DisabledByPolicy,
        ] {
            assert!(!is_on(state));
            let error = check_enabled(state).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        }
    }

    #[test]
    fn the_startup_task_id_is_the_one_in_the_manifest() {
        let manifest = include_str!("../../../packaging/msix/Package.appxmanifest");
        assert!(manifest.contains(&format!("TaskId=\"{TASK_ID}\"")));
    }

    #[test]
    fn enables_and_disables() {
        let keys = TestKeys::new("toggle");
        let entry = Entry::under(&keys.0);
        let exe = Path::new(r"C:\Carpeta con ñ\nawisimi.exe");
        assert!(!entry.is_enabled(exe));
        entry.disable(exe).unwrap();
        entry.enable(exe).unwrap();
        assert!(entry.is_enabled(exe));
        assert!(entry.is_enabled(Path::new(r"c:\carpeta con ñ\NAWISIMI.exe")));
        entry.disable(exe).unwrap();
        assert!(!entry.is_enabled(exe));
    }

    #[test]
    fn another_copy_is_neither_shown_nor_removed() {
        let keys = TestKeys::new("copy");
        let entry = Entry::under(&keys.0);
        let installed = Path::new(r"C:\a\nawisimi.exe");
        let other = Path::new(r"C:\b\nawisimi.exe");
        entry.enable(installed).unwrap();
        assert!(!entry.is_enabled(other));
        entry.disable(other).unwrap();
        assert!(entry.is_enabled(installed));
    }

    #[test]
    fn respects_the_task_manager_until_it_is_enabled_again() {
        let keys = TestKeys::new("approved");
        let entry = Entry::under(&keys.0);
        let exe = Path::new(r"C:\a\nawisimi.exe");
        entry.enable(exe).unwrap();
        set_approved(&entry, 3);
        assert!(!entry.is_enabled(exe));
        set_approved(&entry, 2);
        assert!(entry.is_enabled(exe));
        set_approved(&entry, 3);
        entry.enable(exe).unwrap();
        assert!(entry.is_enabled(exe));
    }
}
