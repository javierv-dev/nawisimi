//! Apariencia de Windows: preferencia del sistema y barra de título nativa.

#![allow(unsafe_code)]

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{
    DWMWA_CAPTION_COLOR, DWMWA_COLOR_DEFAULT, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{RDW_FRAME, RDW_INVALIDATE, RedrawWindow};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::core::{BOOL, w};

/// `true` si Windows usa el modo oscuro para las apps. Si el valor no existe (Windows sin
/// personalizar) o no se puede leer, el sistema está en claro, que es su modo por defecto.
pub fn system_prefers_dark() -> bool {
    let mut value: u32 = 1;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: `value` y `size` viven durante la llamada y `size` coincide con el búfer.
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&raw mut size),
        )
    };
    result.is_ok() && value == 0
}

/// Aplica al marco nativo el mismo tema resuelto para el contenido de la ventana.
pub fn set_caption_dark_mode(raw: isize, dark: bool) -> windows::core::Result<()> {
    let hwnd = HWND(raw as *mut _);
    let immersive = BOOL::from(dark);
    // DWM puede seguir el tema de la barra de tareas, distinto del de las apps. En oscuro los
    // colores explícitos aseguran que el marco coincida, incluso con el sistema en claro.
    let (caption, text) = if dark {
        (DARK_CAPTION, DARK_CAPTION_TEXT)
    } else {
        (DWMWA_COLOR_DEFAULT, DWMWA_COLOR_DEFAULT)
    };

    // SAFETY: son atributos de un HWND, y los valores locales tienen el tipo y tamaño que DWM
    // espera (BOOL y COLORREF). RedrawWindow solo invalida esa ventana, sin región prestada.
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&raw const immersive).cast(),
            size_of_val(&immersive) as u32,
        )?;
        // Los colores de la barra existen desde Windows 11 (build 22000). En Windows 10 fallan y
        // basta con el modo oscuro de arriba, así que se ignora su error.
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR,
            (&raw const caption).cast(),
            size_of_val(&caption) as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TEXT_COLOR,
            (&raw const text).cast(),
            size_of_val(&text) as u32,
        );
        let _ = RedrawWindow(Some(hwnd), None, None, RDW_INVALIDATE | RDW_FRAME);
    }
    Ok(())
}

/// Fondo y texto de la ventana en oscuro (COLORREF, 0x00BBGGRR). Deben coincidir con
/// `Theme.window` y `Theme.text` de `crates/nawisimi/ui/theme.slint`.
const DARK_CAPTION: u32 = 0x001f_1f1f;
const DARK_CAPTION_TEXT: u32 = 0x00f2_f2f2;

#[cfg(test)]
mod tests {
    #[test]
    fn reads_without_panicking() {
        // Depende de la máquina: solo comprueba que la lectura no falle de forma inesperada.
        let _ = super::system_prefers_dark();
    }
}
