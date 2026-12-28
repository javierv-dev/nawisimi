//! Fuentes instaladas en Windows, para el selector de Configuración › General (decisión 0014).
//!
//! Se leen con DirectWrite, la misma colección con la que Slint busca las fuentes: así todo nombre
//! de la lista le sirve.

#![allow(unsafe_code)]

use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_NORMAL, DWriteCreateFactory, IDWriteFactory, IDWriteFontFamily,
};
use windows::core::{BOOL, Result, w};

/// Letras que debe tener una fuente para estar en la lista. Las de símbolos e íconos no las tienen,
/// aunque no siempre se declaran como tales (`IsSymbolFont`).
const REQUIRED_LETTERS: [char; 2] = ['a', 'ñ'];

/// Nombres de las familias instaladas que sirven para leer texto, en orden alfabético.
pub fn installed_families() -> Result<Vec<String>> {
    let mut names = Vec::new();
    // SAFETY: llamadas COM a objetos que viven hasta el final del bloque; la variable de salida es
    // local y del tipo que DirectWrite espera.
    unsafe {
        let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let mut collection = None;
        factory.GetSystemFontCollection(&mut collection, false)?;
        if let Some(collection) = collection {
            for index in 0..collection.GetFontFamilyCount() {
                // Una fuente dañada no debe dejar al usuario sin las demás.
                if let Ok(family) = collection.GetFontFamily(index)
                    && let Ok(true) = is_readable(&family)
                    && let Ok(name) = family_name(&family)
                    && !name.is_empty()
                {
                    names.push(name);
                }
            }
        }
    }
    names.sort_by_cached_key(|name| name.to_lowercase());
    names.dedup();
    Ok(names)
}

fn is_readable(family: &IDWriteFontFamily) -> Result<bool> {
    // SAFETY: llamadas COM sobre una familia válida, sin punteros propios.
    unsafe {
        let font = family.GetFirstMatchingFont(
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
        )?;
        if font.IsSymbolFont().as_bool() {
            return Ok(false);
        }
        for letter in REQUIRED_LETTERS {
            if !font.HasCharacter(u32::from(letter))?.as_bool() {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// El nombre en inglés o, si no tiene, el primero.
fn family_name(family: &IDWriteFontFamily) -> Result<String> {
    // SAFETY: las variables de salida son locales, y el búfer tiene lugar para el texto y el cero
    // final que escribe `GetString`.
    unsafe {
        let names = family.GetFamilyNames()?;
        let mut index = 0;
        let mut exists = BOOL::default();
        names.FindLocaleName(w!("en-us"), &mut index, &mut exists)?;
        if !exists.as_bool() {
            index = 0;
        }
        let length = names.GetStringLength(index)? as usize;
        let mut buffer = vec![0u16; length + 1];
        names.GetString(index, &mut buffer)?;
        Ok(String::from_utf16_lossy(&buffer[..length]))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn lists_text_fonts_sorted_and_without_icon_fonts() {
        let names = installed_families().unwrap();
        // Vienen con todo Windows.
        for expected in ["Arial", "Segoe UI"] {
            assert!(names.iter().any(|name| name == expected), "{names:?}");
        }
        for icons in ["Segoe Fluent Icons", "Segoe MDL2 Assets", "Webdings"] {
            assert!(!names.iter().any(|name| name == icons), "{icons}");
        }
        assert!(
            names
                .windows(2)
                .all(|pair| pair[0] != pair[1] && pair[0].to_lowercase() <= pair[1].to_lowercase()),
            "{names:?}"
        );
    }
}
