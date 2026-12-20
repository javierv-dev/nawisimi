//! Tema de Windows (claro u oscuro) para el modo "sistema" de la configuración.

#![allow(unsafe_code)]

use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::core::w;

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

#[cfg(test)]
mod tests {
    #[test]
    fn reads_without_panicking() {
        // Depende de la máquina: solo comprueba que la lectura no falle de forma inesperada.
        let _ = super::system_prefers_dark();
    }
}
