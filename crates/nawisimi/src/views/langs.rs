//! Idiomas en la interfaz: nombre y orden en que se ofrecen, según el idioma de la interfaz.

use nawisimi_core::Lang;

use crate::i18n::{self, UiLang};

/// Nombre de un idioma en el idioma de la interfaz, para selectores y listas.
pub fn lang_name(lang: Lang) -> &'static str {
    match i18n::current() {
        UiLang::Spanish => spanish_name(lang),
        UiLang::English => english_name(lang),
    }
}

fn spanish_name(lang: Lang) -> &'static str {
    match lang {
        Lang::Arabic => "Árabe",
        Lang::ChineseSimplified => "Chino simplificado",
        Lang::ChineseTraditional => "Chino tradicional",
        Lang::Dutch => "Neerlandés",
        Lang::English => "Inglés",
        Lang::French => "Francés",
        Lang::German => "Alemán",
        Lang::Hindi => "Hindi",
        Lang::Indonesian => "Indonesio",
        Lang::Italian => "Italiano",
        Lang::Japanese => "Japonés",
        Lang::Korean => "Coreano",
        Lang::Polish => "Polaco",
        Lang::Portuguese => "Portugués",
        Lang::Russian => "Ruso",
        Lang::Spanish => "Español",
        Lang::Thai => "Tailandés",
        Lang::Turkish => "Turco",
        Lang::Ukrainian => "Ucraniano",
        Lang::Vietnamese => "Vietnamita",
    }
}

/// `Lang::english_name`, salvo el chino: «Chinese (Simplified)» en vez de «Simplified Chinese»
/// deja las dos variantes juntas en la lista alfabética.
fn english_name(lang: Lang) -> &'static str {
    match lang {
        Lang::ChineseSimplified => "Chinese (Simplified)",
        Lang::ChineseTraditional => "Chinese (Traditional)",
        other => other.english_name(),
    }
}

/// Los idiomas en orden alfabético del español (`Lang::ALL` está en el del inglés).
const BY_SPANISH_NAME: [Lang; 20] = [
    Lang::German,
    Lang::Arabic,
    Lang::ChineseSimplified,
    Lang::ChineseTraditional,
    Lang::Korean,
    Lang::Spanish,
    Lang::French,
    Lang::Hindi,
    Lang::Indonesian,
    Lang::English,
    Lang::Italian,
    Lang::Japanese,
    Lang::Dutch,
    Lang::Polish,
    Lang::Portuguese,
    Lang::Russian,
    Lang::Thai,
    Lang::Turkish,
    Lang::Ukrainian,
    Lang::Vietnamese,
];

/// Los idiomas en el orden en que se listan: alfabético según el nombre que se muestra. Los
/// índices de los selectores de la interfaz son posiciones de esta lista, así que cambian con
/// el idioma de la interfaz.
pub fn langs_in_order() -> &'static [Lang; 20] {
    match i18n::current() {
        UiLang::Spanish => &BY_SPANISH_NAME,
        // Con los nombres de `english_name`, el orden del enum ya es alfabético.
        UiLang::English => &Lang::ALL,
    }
}

/// Posición de `lang` en [`langs_in_order`].
pub fn lang_position(lang: Lang) -> usize {
    langs_in_order()
        .iter()
        .position(|candidate| *candidate == lang)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_language_is_listed_once_in_each_order() {
        for order in [&BY_SPANISH_NAME, &Lang::ALL] {
            let mut sorted = order.to_vec();
            sorted.sort();
            sorted.dedup();
            assert_eq!(sorted.len(), Lang::ALL.len());
        }
    }

    #[test]
    fn each_order_is_alphabetical_by_the_name_that_is_shown() {
        for lang_in_ui in [UiLang::Spanish, UiLang::English] {
            i18n::with_lang(lang_in_ui, || {
                let names: Vec<&str> = langs_in_order()
                    .iter()
                    .map(|lang| lang_name(*lang))
                    .collect();
                // Sin tildes ni mayúsculas, como ordena un diccionario.
                let key = |name: &str| {
                    name.to_lowercase()
                        .replace('á', "a")
                        .replace('é', "e")
                        .replace('í', "i")
                        .replace('ó', "o")
                        .replace('ú', "u")
                };
                let mut sorted = names.clone();
                sorted.sort_by_key(|name| key(name));
                assert_eq!(names, sorted, "{lang_in_ui:?}");
            });
        }
    }

    #[test]
    fn names_follow_the_interface_language() {
        assert_eq!(lang_name(Lang::English), "Inglés");
        i18n::with_lang(UiLang::English, || {
            assert_eq!(lang_name(Lang::Spanish), "Spanish");
            assert_eq!(lang_name(Lang::ChineseSimplified), "Chinese (Simplified)");
            for lang in Lang::ALL {
                if !matches!(lang, Lang::ChineseSimplified | Lang::ChineseTraditional) {
                    assert_eq!(lang_name(lang), lang.english_name());
                }
            }
        });
    }

    #[test]
    fn position_matches_the_order() {
        for lang_in_ui in [UiLang::Spanish, UiLang::English] {
            i18n::with_lang(lang_in_ui, || {
                for lang in Lang::ALL {
                    assert_eq!(langs_in_order()[lang_position(lang)], lang);
                }
            });
        }
    }
}
