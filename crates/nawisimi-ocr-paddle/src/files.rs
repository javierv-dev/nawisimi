//! Dónde están el ejecutable del motor y sus modelos.
//!
//! Van junto a `nawisimi.exe` (en la instalación de Velopack, `current\`). Para desarrollar, la
//! variable `NAWISIMI_OCR_DIR` apunta a otra carpeta con la misma estructura: `nawisimi-ocr.exe` y
//! `models\`. Se busca en cada uso (son un par de consultas al disco), así que dejar los archivos
//! con la app abierta basta.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use nawisimi_ocr_protocol::{ENGINE_EXE_NAME, MODEL_FILES, MODELS_DIR_NAME};

/// Variable de entorno que reemplaza la carpeta de búsqueda.
pub const DIR_ENV: &str = "NAWISIMI_OCR_DIR";

/// Los archivos que el motor necesita, ya encontrados.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineFiles {
    pub exe: PathBuf,
    pub models: PathBuf,
}

/// Qué falta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Missing {
    /// No está `nawisimi-ocr.exe`.
    Engine,
    /// Falta la carpeta `models\` o alguno de sus tres archivos.
    Models,
}

/// Comprueba que `dir` tenga el motor y los tres modelos.
pub fn locate_in(dir: &Path) -> Result<EngineFiles, Missing> {
    let exe = dir.join(ENGINE_EXE_NAME);
    if !exe.is_file() {
        return Err(Missing::Engine);
    }
    let models = dir.join(MODELS_DIR_NAME);
    if MODEL_FILES.iter().any(|name| !models.join(name).is_file()) {
        return Err(Missing::Models);
    }
    Ok(EngineFiles { exe, models })
}

/// La carpeta donde buscar: la de `NAWISIMI_OCR_DIR` si tiene valor (y entonces no se mira otra, para
/// que un error de ruta no pase inadvertido) y, si no, la del ejecutable de nawisimi.
pub fn search_dir(override_dir: Option<OsString>, current_exe: Option<&Path>) -> Option<PathBuf> {
    match override_dir.filter(|value| !value.is_empty()) {
        Some(dir) => Some(PathBuf::from(dir)),
        None => current_exe.and_then(Path::parent).map(Path::to_path_buf),
    }
}

/// Cómo se elige la carpeta.
#[derive(Debug, Clone)]
pub enum Locator {
    /// `NAWISIMI_OCR_DIR` o la carpeta de `nawisimi.exe`.
    Default,
    /// Una carpeta fija (pruebas).
    Fixed(PathBuf),
}

impl Locator {
    pub fn locate(&self) -> Result<EngineFiles, Missing> {
        match self {
            Self::Fixed(dir) => locate_in(dir),
            Self::Default => {
                let exe = std::env::current_exe().ok();
                let dir = search_dir(std::env::var_os(DIR_ENV), exe.as_deref());
                dir.map_or(Err(Missing::Engine), |dir| locate_in(&dir))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::fs;

    use super::*;

    fn install(dir: &Path, with_exe: bool, models: &[&str]) {
        if with_exe {
            fs::write(dir.join(ENGINE_EXE_NAME), b"exe").unwrap();
        }
        fs::create_dir_all(dir.join(MODELS_DIR_NAME)).unwrap();
        for name in models {
            fs::write(dir.join(MODELS_DIR_NAME).join(name), b"x").unwrap();
        }
    }

    #[test]
    fn finds_the_engine_and_the_three_models() {
        let dir = tempfile::tempdir().unwrap();
        install(dir.path(), true, &MODEL_FILES);
        let files = locate_in(dir.path()).unwrap();
        assert_eq!(files.exe, dir.path().join("nawisimi-ocr.exe"));
        assert_eq!(files.models, dir.path().join("models"));
    }

    #[test]
    fn reports_what_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(locate_in(dir.path()), Err(Missing::Engine));
        // Sin el ejecutable, aunque estén los modelos.
        install(dir.path(), false, &MODEL_FILES);
        assert_eq!(locate_in(dir.path()), Err(Missing::Engine));
        // Con el ejecutable, cada modelo que falta se nota.
        for missing in 0..MODEL_FILES.len() {
            let dir = tempfile::tempdir().unwrap();
            let present: Vec<&str> = MODEL_FILES
                .iter()
                .enumerate()
                .filter(|(index, _)| *index != missing)
                .map(|(_, name)| *name)
                .collect();
            install(dir.path(), true, &present);
            assert_eq!(locate_in(dir.path()), Err(Missing::Models), "sin {missing}");
        }
        // Una carpeta que no existe.
        assert_eq!(
            locate_in(&dir.path().join("no-existe")),
            Err(Missing::Engine)
        );
    }

    #[test]
    fn a_folder_instead_of_a_file_does_not_count() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join(ENGINE_EXE_NAME)).unwrap();
        assert_eq!(locate_in(dir.path()), Err(Missing::Engine));
    }

    #[test]
    fn the_environment_variable_wins_over_the_executable_folder() {
        let exe = Path::new("C:\\app\\current\\nawisimi.exe");
        assert_eq!(
            search_dir(Some("D:\\motor".into()), Some(exe)),
            Some(PathBuf::from("D:\\motor"))
        );
        assert_eq!(
            search_dir(None, Some(exe)),
            Some(PathBuf::from("C:\\app\\current"))
        );
        // Vacía vale como si no estuviera.
        assert_eq!(
            search_dir(Some(OsString::new()), Some(exe)),
            Some(PathBuf::from("C:\\app\\current"))
        );
        assert_eq!(search_dir(None, None), None);
    }

    #[test]
    fn a_fixed_locator_ignores_the_environment() {
        let dir = tempfile::tempdir().unwrap();
        install(dir.path(), true, &MODEL_FILES);
        assert!(Locator::Fixed(dir.path().to_path_buf()).locate().is_ok());
        assert_eq!(
            Locator::Fixed(dir.path().join("otra")).locate(),
            Err(Missing::Engine)
        );
    }
}
