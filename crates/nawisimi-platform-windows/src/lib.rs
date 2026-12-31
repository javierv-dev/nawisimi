//! Integración con Windows. No conoce Slint: recibe el HWND como entero.

pub mod audio;
pub mod autostart;
pub mod capture;
pub mod clipboard;
pub mod clipboard_watch;
pub mod fonts;
pub mod hotkeys;
pub mod locale;
pub mod ocr;
pub mod package;
pub mod popup;
pub mod selection;
pub mod shell_icons;
pub mod single_instance;
pub mod speech;
pub mod theme;

/// Texto de un `HSTRING` de WinRT. windows-rs no lo muestra con `Display`; UTF-16 inválido se
/// reemplaza en vez de fallar.
pub(crate) fn utf8(text: &windows::core::HSTRING) -> String {
    String::from_utf16_lossy(text)
}
