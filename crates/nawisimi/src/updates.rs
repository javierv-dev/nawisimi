//! Actualizaciones con Velopack (decisión 0009): se busca y se descarga en segundo plano, se avisa
//! en Configuración › Acerca de y se instala al cerrar nawisimi, sin reiniciarla.
//!
//! Los errores de red o de Velopack solo van al log (`warn`): una actualización que falla no debe
//! molestar a quien está traduciendo. Se registra solo el tipo de error (`error_kind`): el texto de
//! Velopack puede traer rutas con el nombre de usuario o URLs con consulta. La fuente es un
//! repositorio público y se consulta sin token.

use std::panic::{self, AssertUnwindSafe};
use std::sync::{Mutex, PoisonError};
use std::thread;

use nawisimi_platform_windows::package::is_packaged;
use nawisimi_platform_windows::{autostart, shell_icons};
use nawisimi_storage::AppConfig;
use velopack::sources::GithubSource;
use velopack::{UpdateCheck, UpdateInfo, UpdateManager, VelopackApp, VelopackAsset};

use crate::views;

/// Repositorio donde se publican los releases: el mismo de `Cargo.toml`, para no repetirlo.
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

/// Una actualización ya descargada, lista para instalarse cuando el proceso termine.
struct Downloaded {
    manager: UpdateManager,
    asset: VelopackAsset,
}

static DOWNLOADED: Mutex<Option<Downloaded>> = Mutex::new(None);

/// Atiende los argumentos con que Velopack lanza la app al instalar, actualizar o desinstalar.
/// Debe ser lo primero de `main`: en esos casos hace su trabajo y termina el proceso, y si hay una
/// versión descargada que no se llegó a instalar, la instala y reinicia la app. Fuera de una
/// instalación de Velopack (por ejemplo con `cargo run`) no hace nada.
pub fn init() {
    // La edición de Microsoft Store la instala y actualiza Windows (decisión 0015).
    if is_packaged() {
        return;
    }
    VelopackApp::build()
        // Lo ejecuta la versión nueva, ya instalada. Sin esto, el acceso directo del escritorio puede
        // seguir con el ícono de la versión anterior.
        .on_after_update_fast_callback(|_| shell_icons::refresh())
        // Sin esto, Windows seguiría buscando en cada arranque un ejecutable que ya no existe. El
        // error se ignora: aún no hay log y no debe detener la desinstalación.
        .on_before_uninstall_fast_callback(|_| {
            let _ = autostart::set_enabled(false);
        })
        .run();
}

/// Busca una versión nueva y, si la hay, la descarga. Vuelve enseguida: el trabajo corre en un hilo
/// propio (no en tokio, para que un cierre de la app no espere a una descarga a medias).
pub fn start(config: &AppConfig) {
    if is_packaged() {
        tracing::debug!("las actualizaciones están a cargo de Microsoft Store");
        return;
    }
    if !should_check(config) {
        tracing::debug!("la búsqueda de actualizaciones está desactivada en la configuración");
        return;
    }
    let spawned = thread::Builder::new()
        .name("nawisimi-updates".into())
        .spawn(check_and_download);
    if let Err(error) = spawned {
        tracing::warn!("no se pudo iniciar la búsqueda de actualizaciones: {error}");
    }
}

/// Si hay una actualización descargada, pide a Velopack que la instale cuando este proceso
/// termine. Se llama una vez, al salir del bucle de eventos.
///
/// Usa `wait_exit_then_apply_updates` y no `apply_updates_and_exit`: esta última termina el
/// proceso en el acto con `exit(0)`, y aquí `main` todavía tiene que soltar el log y la bandeja.
/// Con `wait_exit_then_apply_updates` el actualizador (`Update.exe`) queda esperando a que este
/// proceso salga por su cuenta. Con `restart = false` no vuelve a abrir nawisimi; con
/// `silent = true` no muestra ventanas.
///
/// Nunca falla ni se detiene: salir no puede depender de esto.
pub fn apply_on_exit() {
    let downloaded = DOWNLOADED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    let Some(downloaded) = downloaded else { return };
    // Velopack usa `unwrap` en algunos caminos; un pánico aquí no debe romper el cierre.
    let result = panic::catch_unwind(AssertUnwindSafe(|| {
        downloaded.manager.wait_exit_then_apply_updates(
            &downloaded.asset,
            true,
            false,
            Vec::<String>::new(),
        )
    }));
    match result {
        Ok(Ok(())) => tracing::info!(
            version = %downloaded.asset.Version,
            "la actualización se instalará cuando nawisimi termine"
        ),
        Ok(Err(error)) => {
            tracing::warn!(
                kind = error_kind(&error),
                "no se pudo iniciar el instalador de la actualización"
            )
        }
        Err(_) => tracing::warn!("falló el instalador de la actualización"),
    }
}

/// ¿Hay que buscar actualizaciones? Solo si el usuario no las desactivó.
fn should_check(config: &AppConfig) -> bool {
    config.check_updates
}

/// La actualización a descargar, si la búsqueda encontró una.
fn available(check: UpdateCheck) -> Option<Box<UpdateInfo>> {
    match check {
        UpdateCheck::UpdateAvailable(info) => Some(info),
        UpdateCheck::NoUpdateAvailable | UpdateCheck::RemoteIsEmpty => None,
    }
}

/// El tipo de error de Velopack, sin su texto (ver el comentario del módulo).
fn error_kind(error: &velopack::Error) -> &'static str {
    use velopack::Error;
    match error {
        Error::FileNotFound(_) => "archivo no encontrado",
        Error::Io(_) => "entrada/salida",
        Error::ChecksumInvalid(..) | Error::SizeInvalid(..) => "paquete dañado",
        Error::Zip(_) => "zip",
        Error::Network(_) => "red",
        Error::Json(_) => "json",
        Error::Semver(_) => "versión",
        Error::InvalidPackage(_) => "paquete inválido",
        Error::NotInstalled(_) => "no instalada",
        Error::NotSupported(_) => "no soportado",
        Error::Win32(_) => "win32",
        Error::Other(_) => "otro",
    }
}

fn check_and_download() {
    let source = GithubSource::new(REPOSITORY, None, false);
    // Falla si nawisimi no está instalada con Velopack (`cargo run`, un exe suelto): no es un error.
    let manager = match UpdateManager::new(source, None, None) {
        Ok(manager) => manager,
        Err(error) => {
            tracing::debug!(
                kind = error_kind(&error),
                "nawisimi no está instalada con Velopack; sin actualizaciones"
            );
            return;
        }
    };
    tracing::info!(
        current = %manager.get_current_version_as_string(),
        "buscando actualizaciones"
    );

    let check = match manager.check_for_updates() {
        Ok(check) => check,
        Err(error) => {
            tracing::warn!(
                kind = error_kind(&error),
                "no se pudo buscar actualizaciones"
            );
            return;
        }
    };
    let Some(update) = available(check) else {
        tracing::info!("nawisimi está al día");
        return;
    };
    let asset = update.TargetFullRelease.clone();
    tracing::info!(version = %asset.Version, "hay una versión nueva; se descarga");
    if let Err(error) = manager.download_updates(&update, None) {
        tracing::warn!(
            kind = error_kind(&error),
            "no se pudo descargar la actualización"
        );
        return;
    }
    tracing::info!(version = %asset.Version, "actualización descargada");

    let version = asset.Version.clone();
    *DOWNLOADED.lock().unwrap_or_else(PoisonError::into_inner) =
        Some(Downloaded { manager, asset });
    // Las ventanas viven en el hilo de la interfaz. Si el bucle ya terminó, no hay a quién avisar.
    if slint::invoke_from_event_loop(move || views::about::set_update(Some(version))).is_err() {
        tracing::debug!("no se pudo avisar de la actualización: la interfaz ya terminó");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_checks_only_when_the_setting_is_on() {
        let mut config = AppConfig::default();
        assert!(should_check(&config), "activado por defecto");
        config.check_updates = false;
        assert!(!should_check(&config));
    }

    #[test]
    fn only_a_newer_release_is_downloaded() {
        assert!(available(UpdateCheck::NoUpdateAvailable).is_none());
        assert!(available(UpdateCheck::RemoteIsEmpty).is_none());

        let mut info = UpdateInfo::default();
        info.TargetFullRelease.Version = "0.2.0".into();
        let found = available(UpdateCheck::UpdateAvailable(Box::new(info)));
        let version = found.map(|update| update.TargetFullRelease.Version);
        assert_eq!(version.as_deref(), Some("0.2.0"));
    }

    #[test]
    fn the_source_is_the_public_github_repository() {
        // `GithubSource::new` entra en pánico con una URL inválida: se comprueba antes de publicar.
        assert!(
            REPOSITORY.starts_with("https://github.com/"),
            "repository de Cargo.toml: {REPOSITORY}"
        );
        let _ = GithubSource::new(REPOSITORY, None, false);
    }

    #[test]
    fn applying_without_a_download_does_nothing() {
        // No hay instalación de Velopack en las pruebas: si tocara algo, fallaría o se colgaría.
        apply_on_exit();
    }
}
