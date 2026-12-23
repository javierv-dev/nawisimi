use std::path::PathBuf;

use directories::BaseDirs;

use crate::StorageError;

/// `%APPDATA%\nawisimi`. Se usa `BaseDirs` y no `ProjectDirs` porque este último agrega una
/// subcarpeta `config` en Windows y la arquitectura fija `%APPDATA%\nawisimi\config.toml`.
pub(crate) fn app_dir() -> Result<PathBuf, StorageError> {
    let base = BaseDirs::new().ok_or(StorageError::NoAppDirectory)?;
    Ok(base.config_dir().join("nawisimi"))
}
