//! Almacenamiento local: configuración en TOML, API keys en el Administrador de credenciales de
//! Windows e historial en SQLite. No conoce la interfaz ni a los proveedores concretos.
//!
//! Todo es síncrono. La app llama a `History` con `spawn_blocking` (ver «Modelo de hilos» en
//! `docs/arquitectura.md`).

#![forbid(unsafe_code)]

pub mod accounts;
pub mod config;
pub mod error;
pub mod history;
pub mod migrations;
pub mod secrets;

mod paths;

pub use accounts::{
    ProviderAccount, ProviderAccounts, activate_account, add_account, next_account_id,
    recover_accounts, remove_account, rename_account,
};
pub use config::{
    AppConfig, ConfigValue, ConfigWarning, DEFAULT_TEXT_SIZE, DEFAULT_UI_SCALE, LoadedConfig,
    OcrEngine, Shortcuts, TEXT_SIZES, ThemeMode, UI_SCALES, UiLanguage,
};
pub use error::StorageError;
pub use history::{
    History, HistoryEntry, HistoryOutcome, HistoryResult, MAX_HISTORY_ENTRIES, NewHistoryEntry,
};
pub use secrets::{
    CredentialManager, MemorySecretStore, SecretStore, clear_secret, load_settings,
    load_settings_with_warnings, save_settings,
};
