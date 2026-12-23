//! Idioma de la interfaz de Windows, para el modo «según Windows» de la configuración.

#![allow(unsafe_code)]

use windows::Win32::Globalization::GetUserDefaultUILanguage;

/// Idioma primario de español dentro de un LANGID (`LANG_SPANISH` de winnt.h).
const LANG_SPANISH: u16 = 0x0A;

/// `true` si el idioma de la interfaz de Windows para este usuario es español, de cualquier país
/// (`es-ES`, `es-MX`, `es-AR`…).
pub fn system_ui_is_spanish() -> bool {
    // SAFETY: no recibe punteros ni tiene precondiciones.
    let language_id = unsafe { GetUserDefaultUILanguage() };
    is_spanish(language_id)
}

/// Un LANGID son 16 bits: los 10 de abajo son el idioma primario y los 6 de arriba, la variante
/// regional (`PRIMARYLANGID` de winnt.h).
fn is_spanish(language_id: u16) -> bool {
    language_id & 0x03FF == LANG_SPANISH
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_spanish_variant_counts_as_spanish() {
        // es-ES (tradicional), es-MX, es-AR y es-ES moderno.
        for id in [0x040A, 0x080A, 0x2C0A, 0x0C0A] {
            assert!(is_spanish(id), "{id:#06x}");
        }
    }

    #[test]
    fn other_languages_do_not() {
        // en-US, en-GB, pt-BR, fr-FR, ca-ES (catalán: comparte el país, no el idioma).
        for id in [0x0409, 0x0809, 0x0416, 0x040C, 0x0403] {
            assert!(!is_spanish(id), "{id:#06x}");
        }
    }

    #[test]
    fn reads_without_panicking() {
        // Depende de la máquina: solo comprueba que la lectura no falle.
        let _ = system_ui_is_spanish();
    }
}
