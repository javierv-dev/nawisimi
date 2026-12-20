use std::rc::Rc;

use crate::TrayIcon;
use crate::views::{about, history, main_window::MainWindowView, settings};

/// El ícono vive mientras exista el valor devuelto. El clic izquierdo abre la ventana (tray.slint).
pub fn create(view: Rc<MainWindowView>) -> Result<TrayIcon, slint::PlatformError> {
    let tray = TrayIcon::new()?;

    tray.on_open_window(move || view.show_at_cursor(true));
    tray.on_open_settings(settings::open);
    tray.on_open_history(history::open);
    tray.on_open_about(about::open);
    tray.on_quit(|| {
        let _ = slint::quit_event_loop();
    });

    tray.show()?;
    Ok(tray)
}
