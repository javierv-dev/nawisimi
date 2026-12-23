//! Logs de la app: un archivo por día en `%LOCALAPPDATA%\nawisimi-data\logs\`.
//!
//! Regla de privacidad: ningún log lleva texto del usuario (seleccionado, reconocido, traducido ni
//! del portapapeles), API keys, URLs con consulta ni valores de configuración de proveedores. Solo
//! categorías, ids, longitudes, duraciones y códigos de estado.

use std::io;
use std::path::PathBuf;

use directories::BaseDirs;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::filter::EnvFilter;
use tracing_subscriber::fmt;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

/// Variable de entorno que reemplaza el filtro por defecto (formato de `EnvFilter`, por ejemplo
/// `NAWISIMI_LOG=debug` o `NAWISIMI_LOG=warn,nawisimi=debug`).
const FILTER_VARIABLE: &str = "NAWISIMI_LOG";

/// Archivos de log que se conservan: uno por día. Son 8 para cubrir 7 días completos, porque
/// tracing-appender cuenta el archivo del día en curso al borrar los viejos.
const MAX_LOG_FILES: usize = 8;

/// Filtro por defecto: `info` para el código de nawisimi y `warn` para el resto. Las librerías de
/// red se nombran aunque el nivel global ya sea `warn`: `hyper` y `reqwest` registran cada
/// conexión, y así queda a la vista que no deben subir de nivel aunque alguien cambie el global.
const DEFAULT_FILTER: &str = "warn,\
    nawisimi=info,nawisimi_core=info,nawisimi_providers=info,nawisimi_providers_unofficial=info,\
    nawisimi_platform_windows=info,nawisimi_storage=info,\
    hyper=warn,hyper_util=warn,reqwest=warn,rustls=warn,h2=warn,tungstenite=warn,\
    tokio_tungstenite=warn";

/// Activa el logging y devuelve el guardián del writer no bloqueante: `main` debe conservarlo hasta
/// salir, porque al soltarse vuelca a disco lo que quede en cola. Si no se puede crear la carpeta
/// de logs, la app sigue sin archivo (en debug, igual escribe a stderr).
#[must_use = "al soltar el guardián se pierden los últimos logs"]
pub fn init() -> Option<WorkerGuard> {
    let (filter, filter_error) = build_filter(std::env::var(FILTER_VARIABLE).ok().as_deref());

    let mut log_error = None;
    let (file_layer, guard) = match open_log_file() {
        Ok(appender) => {
            let (writer, guard) = tracing_appender::non_blocking(appender);
            // Sin colores: un archivo con secuencias ANSI no se lee en el Bloc de notas.
            let layer = fmt::layer().with_ansi(false).with_writer(writer);
            (Some(layer), Some(guard))
        }
        Err(error) => {
            log_error = Some(error);
            (None, None)
        }
    };
    // En release la app no tiene consola (windows_subsystem = "windows"); en debug sí.
    let stderr_layer = cfg!(debug_assertions).then(|| fmt::layer().with_writer(io::stderr));

    // `try_init` y no `init`: si ya hay un suscriptor (por ejemplo en una prueba), no se entra en
    // pánico por logs.
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(file_layer)
        .with(stderr_layer)
        .try_init();

    // Los avisos de arranque se emiten ya con el suscriptor activo.
    if let Some(error) = filter_error {
        tracing::warn!(
            "{FILTER_VARIABLE} no es un filtro válido ({error}); se usa el de por defecto"
        );
    }
    if let Some(error) = log_error {
        tracing::warn!(
            "no se pudo abrir la carpeta de logs ({error}); la app sigue sin archivo de logs"
        );
    }
    guard
}

/// Librerías de red que en `debug` registran URLs completas (con su consulta) y conexiones.
const NETWORK_CRATES: [&str; 7] = [
    "hyper",
    "hyper_util",
    "reqwest",
    "rustls",
    "h2",
    "tungstenite",
    "tokio_tungstenite",
];

/// Filtro a usar y, si `NAWISIMI_LOG` venía mal escrita, el motivo. El valor reemplaza al filtro por
/// defecto en vez de sumarse: así `NAWISIMI_LOG=error` silencia de verdad. Pero las librerías de red
/// quedan en `warn` salvo que se nombren a propósito: un `NAWISIMI_LOG=debug` para diagnosticar
/// nawisimi no debe dejar en el archivo las URLs que se piden.
fn build_filter(custom: Option<&str>) -> (EnvFilter, Option<String>) {
    let default = || EnvFilter::new(DEFAULT_FILTER);
    match custom.map(str::trim).filter(|value| !value.is_empty()) {
        None => (default(), None),
        Some(value) => match EnvFilter::try_new(with_network_caps(value)) {
            Ok(filter) => (filter, None),
            Err(error) => (default(), Some(error.to_string())),
        },
    }
}

/// Agrega `warn` para cada librería de red que `filter` no menciona.
fn with_network_caps(filter: &str) -> String {
    let mut result = filter.to_owned();
    for name in NETWORK_CRATES {
        let named = filter
            .split(',')
            .any(|directive| directive.trim().split(['=', '[']).next() == Some(name));
        if !named {
            result.push_str(&format!(",{name}=warn"));
        }
    }
    result
}

/// Carpeta de logs: `%LOCALAPPDATA%\nawisimi-data\logs`. Va en `Local` y no en `Roaming` porque los
/// logs no deben sincronizarse entre equipos. No va en `%LOCALAPPDATA%\nawisimi`: esa es la carpeta
/// de instalación de Velopack, y si ya existe el instalador se niega a instalar.
fn log_directory() -> Option<PathBuf> {
    Some(
        BaseDirs::new()?
            .data_local_dir()
            .join("nawisimi-data")
            .join("logs"),
    )
}

/// Archivo del día, p. ej. `nawisimi.2026-01-31.log` (la fecha es UTC), con rotación diaria. El
/// appender crea la carpeta si falta y borra los archivos más viejos.
fn open_log_file() -> Result<RollingFileAppender, String> {
    let directory = log_directory().ok_or("no se encontró %LOCALAPPDATA%")?;
    RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix("nawisimi")
        .filename_suffix("log")
        .max_log_files(MAX_LOG_FILES)
        .build(directory)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_filter_quiets_network_crates() {
        for directive in [
            "reqwest=warn",
            "hyper=warn",
            "rustls=warn",
            "h2=warn",
            "tungstenite=warn",
        ] {
            assert!(DEFAULT_FILTER.contains(directive), "falta {directive}");
        }
    }

    #[test]
    fn default_filter_parses_and_covers_every_nawisimi_crate() {
        assert!(EnvFilter::try_new(DEFAULT_FILTER).is_ok());
        for krate in [
            "nawisimi=info",
            "nawisimi_core=info",
            "nawisimi_providers=info",
            "nawisimi_providers_unofficial=info",
            "nawisimi_platform_windows=info",
            "nawisimi_storage=info",
        ] {
            assert!(DEFAULT_FILTER.contains(krate), "falta {krate}");
        }
    }

    #[test]
    fn custom_filter_replaces_the_default() {
        let (filter, error) = build_filter(Some("nawisimi=debug"));
        assert!(error.is_none());
        let shown = filter.to_string();
        assert!(shown.contains("nawisimi=debug"), "{shown}");
        assert!(!shown.contains("nawisimi=info"), "{shown}");
    }

    #[test]
    fn custom_filter_keeps_network_crates_quiet_unless_named() {
        let capped = with_network_caps("debug");
        assert!(capped.starts_with("debug,"));
        for name in NETWORK_CRATES {
            assert!(capped.contains(&format!(",{name}=warn")), "{capped}");
        }
        // Nombrada a propósito, se respeta; `hyper_util` no cuenta como `hyper`.
        let named = with_network_caps("debug,reqwest=trace,hyper_util=debug");
        assert!(!named.contains("reqwest=warn"), "{named}");
        assert!(!named.contains("hyper_util=warn"), "{named}");
        assert!(named.contains(",hyper=warn"), "{named}");
        assert!(EnvFilter::try_new(&named).is_ok());
    }

    #[test]
    fn invalid_or_empty_custom_filter_falls_back_to_default() {
        let (_, error) = build_filter(Some("nawisimi=nivel_que_no_existe"));
        assert!(error.is_some());
        let (_, error) = build_filter(Some("  "));
        assert!(error.is_none());
        let (_, error) = build_filter(None);
        assert!(error.is_none());
    }
}
