//! Idiomas en la interfaz: nombre y orden en que se ofrecen. Texto de Rust (no de `@tr`); H7 lo
//! pasará a la i18n.

use tikray_core::Lang;

/// Nombre de un idioma en español, para selectores y listas.
pub fn lang_name(lang: Lang) -> &'static str {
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

/// Los idiomas en orden alfabético del español (`Lang::ALL` está en el del inglés).
pub const LANGS_BY_NAME: [Lang; 20] = [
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_language_is_listed_once() {
        let mut sorted = LANGS_BY_NAME.to_vec();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), Lang::ALL.len());
    }
}
