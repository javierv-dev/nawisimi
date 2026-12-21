pub mod about;
pub mod capture_overlay;
pub mod history;
pub mod langs;
pub mod main_window;
pub mod settings;

use raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// HWND de una ventana de Slint, como entero para tikray-platform-windows. Existe recién cuando
/// Slint creó la ventana nativa (después del primer `show`).
pub fn read_hwnd(window: &slint::Window) -> Option<isize> {
    let handle = window.window_handle();
    match handle.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(win32) => Some(win32.hwnd.get()),
        _ => None,
    }
}

/// Si las ventanas van en oscuro según la configuración. `Theme` es un global de Slint y cada
/// ventana tiene su copia: cada vista llama esto al mostrarse y pone `Theme.dark`.
pub fn is_dark() -> bool {
    match crate::app::core().config().theme {
        tikray_storage::ThemeMode::System => tikray_platform_windows::theme::system_prefers_dark(),
        tikray_storage::ThemeMode::Light => false,
        tikray_storage::ThemeMode::Dark => true,
    }
}

/// Cambió el idioma de la interfaz: vuelve a escribir los textos que arma Rust en las ventanas
/// abiertas (los de Slint se actualizan solos). La ventana de configuración se encarga de los
/// suyos y la principal se pone al día con `main_window::config_changed`, que quien guarda ya
/// llama. Hilo de la UI.
pub fn language_changed() {
    history::refresh_language();
    crate::hotkeys::refresh_warning();
}

/// Centra una ventana en el monitor del cursor. Solo al abrirla: si ya está visible, el usuario
/// pudo moverla. Antes de mostrarla por primera vez Slint aún no conoce su tamaño (0x0); en ese
/// caso no hace nada y la vista vuelve a llamar después del primer `show`.
pub fn center_on_cursor_monitor(window: &slint::Window) {
    let size = window.size();
    if size.width == 0 || size.height == 0 {
        return;
    }
    let Some(monitor) = tikray_platform_windows::popup::cursor_monitor() else {
        return;
    };
    let size = (
        i32::try_from(size.width).unwrap_or(i32::MAX),
        i32::try_from(size.height).unwrap_or(i32::MAX),
    );
    let (x, y) = tikray_platform_windows::popup::centered_origin(size, monitor.work_area);
    window.set_position(slint::PhysicalPosition::new(x, y));
}
