use std::rc::Rc;
use std::time::Duration;

use crate::TrayIcon;
use crate::views::main_window::MainWindowView;

/// El ícono vive mientras exista el valor devuelto. El clic izquierdo abre la ventana (tray.slint).
pub fn create(view: Rc<MainWindowView>) -> Result<TrayIcon, slint::PlatformError> {
    let tray = TrayIcon::new()?;

    let open_view = view.clone();
    tray.on_open_window(move || open_view.show_at_cursor(true));

    tray.on_open_without_focus_later(move || {
        let view = view.clone();
        slint::Timer::single_shot(Duration::from_secs(3), move || view.show_at_cursor(false));
    });

    tray.on_quit(|| {
        let _ = slint::quit_event_loop();
    });

    tray.show()?;
    Ok(tray)
}
