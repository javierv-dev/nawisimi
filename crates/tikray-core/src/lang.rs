use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Idiomas que ofrece la app. Cada servicio indica cuáles soporta con
/// `TranslateProvider::supports`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Lang {
    Arabic,
    ChineseSimplified,
    ChineseTraditional,
    Dutch,
    English,
    French,
    German,
    Hindi,
    Indonesian,
    Italian,
    Japanese,
    Korean,
    Polish,
    Portuguese,
    Russian,
    Spanish,
    Thai,
    Turkish,
    Ukrainian,
    Vietnamese,
}

impl Lang {
    pub const ALL: [Self; 20] = [
        Self::Arabic,
        Self::ChineseSimplified,
        Self::ChineseTraditional,
        Self::Dutch,
        Self::English,
        Self::French,
        Self::German,
        Self::Hindi,
        Self::Indonesian,
        Self::Italian,
        Self::Japanese,
        Self::Korean,
        Self::Polish,
        Self::Portuguese,
        Self::Russian,
        Self::Spanish,
        Self::Thai,
        Self::Turkish,
        Self::Ukrainian,
        Self::Vietnamese,
    ];

    /// Etiqueta BCP-47: la usan Windows (voces, OCR), los servicios y el `config.toml`.
    pub const fn code(self) -> &'static str {
        match self {
            Self::Arabic => "ar",
            Self::ChineseSimplified => "zh-Hans",
            Self::ChineseTraditional => "zh-Hant",
            Self::Dutch => "nl",
            Self::English => "en",
            Self::French => "fr",
            Self::German => "de",
            Self::Hindi => "hi",
            Self::Indonesian => "id",
            Self::Italian => "it",
            Self::Japanese => "ja",
            Self::Korean => "ko",
            Self::Polish => "pl",
            Self::Portuguese => "pt",
            Self::Russian => "ru",
            Self::Spanish => "es",
            Self::Thai => "th",
            Self::Turkish => "tr",
            Self::Ukrainian => "uk",
            Self::Vietnamese => "vi",
        }
    }

    /// Nombre en inglés, para las instrucciones de los modelos de lenguaje.
    pub const fn english_name(self) -> &'static str {
        match self {
            Self::Arabic => "Arabic",
            Self::ChineseSimplified => "Simplified Chinese",
            Self::ChineseTraditional => "Traditional Chinese",
            Self::Dutch => "Dutch",
            Self::English => "English",
            Self::French => "French",
            Self::German => "German",
            Self::Hindi => "Hindi",
            Self::Indonesian => "Indonesian",
            Self::Italian => "Italian",
            Self::Japanese => "Japanese",
            Self::Korean => "Korean",
            Self::Polish => "Polish",
            Self::Portuguese => "Portuguese",
            Self::Russian => "Russian",
            Self::Spanish => "Spanish",
            Self::Thai => "Thai",
            Self::Turkish => "Turkish",
            Self::Ukrainian => "Ukrainian",
            Self::Vietnamese => "Vietnamese",
        }
    }

    /// Lee una etiqueta BCP-47 sin distinguir mayúsculas. La región se ignora (`es-MX` es
    /// español), salvo en chino, donde decide la escritura: `zh-TW` y `zh-HK` son tradicional.
    pub fn from_code(tag: &str) -> Option<Self> {
        let tag = tag.trim().to_ascii_lowercase();
        let mut parts = tag.split(['-', '_']);
        let primary = parts.next()?;
        if primary == "zh" {
            // La escritura manda (`zh-Hans-TW` es simplificado); la región decide solo si no hay.
            let rest: Vec<&str> = parts.collect();
            let traditional = if rest.contains(&"hant") {
                true
            } else if rest.contains(&"hans") {
                false
            } else {
                rest.iter().any(|part| matches!(*part, "tw" | "hk" | "mo"))
            };
            return Some(if traditional {
                Self::ChineseTraditional
            } else {
                Self::ChineseSimplified
            });
        }
        Self::ALL.into_iter().find(|lang| lang.code() == primary)
    }
}

impl fmt::Display for Lang {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

/// En el `config.toml` un idioma se guarda como su etiqueta: `target = "es"`.
impl Serialize for Lang {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.code())
    }
}

impl<'de> Deserialize<'de> for Lang {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let tag = String::deserialize(deserializer)?;
        Self::from_code(&tag)
            .ok_or_else(|| serde::de::Error::custom(format!("idioma desconocido: {tag}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_round_trip() {
        for lang in Lang::ALL {
            assert_eq!(Lang::from_code(lang.code()), Some(lang));
        }
    }

    #[test]
    fn reads_regions_and_chinese_scripts() {
        assert_eq!(Lang::from_code("es-MX"), Some(Lang::Spanish));
        assert_eq!(Lang::from_code("EN_us"), Some(Lang::English));
        assert_eq!(Lang::from_code("zh-CN"), Some(Lang::ChineseSimplified));
        assert_eq!(Lang::from_code("zh-TW"), Some(Lang::ChineseTraditional));
        assert_eq!(
            Lang::from_code("zh-Hant-HK"),
            Some(Lang::ChineseTraditional)
        );
        assert_eq!(Lang::from_code("zh-Hans-TW"), Some(Lang::ChineseSimplified));
        assert_eq!(Lang::from_code("xx"), None);
        assert_eq!(Lang::from_code(""), None);
        assert_eq!(Lang::from_code("-"), None);
        assert_eq!(Lang::from_code("es-"), Some(Lang::Spanish));
    }

    #[test]
    fn serializes_as_its_tag() {
        let json = serde_json::to_string(&Lang::ChineseTraditional).unwrap_or_default();
        assert_eq!(json, "\"zh-Hant\"");
        let back: Lang = serde_json::from_str("\"es-MX\"").unwrap_or(Lang::English);
        assert_eq!(back, Lang::Spanish);
        assert!(serde_json::from_str::<Lang>("\"xx\"").is_err());
    }
}
