//! Ventana «Acerca de»: versión, licencia, aviso de servicios no oficiales y el widget
//! `AboutSlint`, que la licencia de Slint pide mostrar (decisión 0004).

use std::cell::RefCell;
use std::rc::Rc;

use slint::ComponentHandle;

use crate::ui::AboutWindow;

thread_local! {
    // Una sola ventana: abrirla de nuevo la trae al frente.
    static VIEW: RefCell<Option<Rc<AboutWindow>>> = const { RefCell::new(None) };
    // Versión ya descargada que se instalará al cerrar tikray. Se guarda aquí y no solo en la
    // ventana porque el aviso puede llegar antes de que alguien abra «Acerca de».
    static UPDATE: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Registra (o borra, con `None`) la versión descargada y la muestra si la ventana está abierta.
/// Hilo de la UI.
pub fn set_update(version: Option<String>) {
    UPDATE.with(|cell| cell.borrow_mut().clone_from(&version));
    let window = VIEW.with(|cell| cell.borrow().clone());
    if let Some(window) = window {
        window.set_update_version(version.unwrap_or_default().into());
    }
}

/// Abre la ventana «Acerca de» (o la trae al frente si ya está abierta).
pub fn open() {
    let window = VIEW.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            match create() {
                Ok(window) => *slot = Some(Rc::new(window)),
                Err(error) => tracing::error!("no se pudo crear la ventana «Acerca de»: {error}"),
            }
        }
        slot.clone()
    });
    let Some(window) = window else { return };
    window
        .global::<crate::ui::Theme>()
        .set_dark(super::is_dark());
    if let Err(error) = super::settings::show_and_focus(&*window) {
        tracing::error!("no se pudo mostrar «Acerca de»: {error}");
    }
}

/// Actualiza el tema de la ventana si está abierta.
pub(super) fn refresh_theme() {
    let window = VIEW.with(|cell| cell.borrow().clone());
    if let Some(window) = window {
        window
            .global::<crate::ui::Theme>()
            .set_dark(super::is_dark());
    }
}

fn create() -> Result<AboutWindow, slint::PlatformError> {
    let window = AboutWindow::new()?;
    window.set_version(env!("CARGO_PKG_VERSION").into());
    window.set_license(env!("CARGO_PKG_LICENSE").into());
    window.set_repository(repository().unwrap_or_default().into());
    window.set_update_version(
        UPDATE
            .with(|cell| cell.borrow().clone().unwrap_or_default())
            .into(),
    );
    Ok(window)
}

/// Dirección del repositorio, si `Cargo.toml` la declara (`repository`).
fn repository() -> Option<&'static str> {
    option_env!("CARGO_PKG_REPOSITORY").filter(|url| !url.is_empty())
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_license_comes_from_cargo() {
        assert_eq!(env!("CARGO_PKG_LICENSE"), "MIT");
    }
}
