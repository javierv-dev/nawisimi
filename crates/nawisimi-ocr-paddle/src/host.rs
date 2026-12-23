//! Lo que el equipo debe tener para que el motor arranque: AVX2 y `DirectML.dll`. Se consulta antes
//! de lanzar el proceso: un motor que no puede arrancar no debe hacer esperar a cada captura.

use std::path::{Path, PathBuf};

/// La DLL de DirectML que importa el `ort` del motor. Windows 10 1903 y posteriores la traen en
/// `System32`; sin ella el motor no arranca (el cargador de Windows lo detiene antes de `main`).
pub const DIRECTML_DLL: &str = "DirectML.dll";

/// Lo que se sabe del equipo. Se arma con [`Host::current`]; las pruebas lo arman a mano.
#[derive(Debug, Clone)]
pub struct Host {
    pub has_avx2: bool,
    /// `%SystemRoot%\System32`.
    pub system_dir: PathBuf,
}

impl Host {
    pub fn current() -> Self {
        let root = std::env::var_os("SystemRoot")
            .filter(|root| !root.is_empty())
            .map_or_else(|| PathBuf::from("C:\\Windows"), PathBuf::from);
        Self {
            has_avx2: has_avx2(),
            system_dir: root.join("System32"),
        }
    }
}

/// ¿Tiene este procesador AVX2? Es lo que comprueba también el motor al arrancar (la comprobación
/// que vale); aquí sirve para no lanzar un proceso que no va a poder y para avisar en Configuración.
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

/// ¿Encontrará el cargador de Windows `DirectML.dll`? Busca primero junto al ejecutable del motor
/// (una compilación de desarrollo la copia ahí) y después en `System32`.
pub fn directml_present(engine_dir: &Path, system_dir: &Path) -> bool {
    engine_dir.join(DIRECTML_DLL).is_file() || system_dir.join(DIRECTML_DLL).is_file()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::fs;

    use super::*;

    #[test]
    fn directml_is_found_next_to_the_engine_or_in_system32() {
        let engine = tempfile::tempdir().unwrap();
        let system = tempfile::tempdir().unwrap();
        assert!(!directml_present(engine.path(), system.path()));

        fs::write(system.path().join(DIRECTML_DLL), b"x").unwrap();
        assert!(directml_present(engine.path(), system.path()));
        fs::remove_file(system.path().join(DIRECTML_DLL)).unwrap();

        fs::write(engine.path().join(DIRECTML_DLL), b"x").unwrap();
        assert!(directml_present(engine.path(), system.path()));
    }

    #[test]
    fn a_folder_named_like_the_dll_does_not_count() {
        let engine = tempfile::tempdir().unwrap();
        let system = tempfile::tempdir().unwrap();
        fs::create_dir(system.path().join(DIRECTML_DLL)).unwrap();
        assert!(!directml_present(engine.path(), system.path()));
    }

    #[test]
    fn the_current_host_points_at_system32() {
        let host = Host::current();
        assert!(host.system_dir.ends_with("System32"));
    }
}
