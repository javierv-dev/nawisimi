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
