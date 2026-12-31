//! Plantillas de proveedores compatibles con OpenAI: URL, modelo y parámetros recomendados con los
//! que se crea una cuenta. Después todo se puede editar.
//!
//! Los datos se revisaron el 2026-12-31 y se revisan al preparar cada versión: los modelos y las
//! condiciones gratuitas cambian seguido.

use nawisimi_core::settings_schema::{SettingValue, SettingsValues};

use crate::openai_compat::DEFAULT_BASE_URL;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenAiTemplate {
    pub id: &'static str,
    pub name: &'static str,
    pub base_url: &'static str,
    pub model: &'static str,
    /// Vacía: la del servidor. Baja, la traducción varía menos; solo se fija en modelos que la
    /// aceptan y cuyo proveedor no pide dejarla en su valor.
    pub temperature: &'static str,
    /// Objeto JSON o vacío.
    pub extra_body: &'static str,
    /// En español: la interfaz la traduce.
    pub note: &'static str,
    /// Página donde se crea la API key.
    pub api_key_url: Option<&'static str>,
    pub requires_api_key: bool,
}

impl OpenAiTemplate {
    /// Los valores con los que se llena una cuenta nueva. Los vacíos no se incluyen.
    pub fn values(&self) -> SettingsValues {
        let mut values = SettingsValues::default();
        for (key, value) in [
            ("base_url", self.base_url),
            ("model", self.model),
            ("temperature", self.temperature),
            ("extra_body", self.extra_body),
        ] {
            if !value.is_empty() {
                values.set(key, SettingValue::Text(value.into()));
            }
        }
        values
    }
}

const LOW_TEMPERATURE: &str = "0.3";

const FREE_WITH_LIMITS: &str = "Gratis con límites.";
const PAID: &str = "De pago.";
const LOCAL: &str = "Local, sin API key. Elige un modelo instalado.";

/// En el orden en que se ofrecen al usuario.
pub const TEMPLATES: [OpenAiTemplate; 10] = [
    OpenAiTemplate {
        id: "openrouter",
        name: "OpenRouter",
        base_url: "https://openrouter.ai/api/v1",
        model: "google/gemma-4-31b-it:free",
        temperature: LOW_TEMPERATURE,
        extra_body: r#"{"reasoning":{"enabled":false}}"#,
        note: FREE_WITH_LIMITS,
        api_key_url: Some("https://openrouter.ai/keys"),
        requires_api_key: true,
    },
    OpenAiTemplate {
        id: "groq",
        name: "Groq",
        base_url: "https://api.groq.com/openai/v1",
        model: "openai/gpt-oss-120b",
        temperature: "",
        extra_body: r#"{"reasoning_effort":"low"}"#,
        note: FREE_WITH_LIMITS,
        api_key_url: Some("https://console.groq.com/keys"),
        requires_api_key: true,
    },
    OpenAiTemplate {
        id: "gemini",
        name: "Google Gemini",
        base_url: "https://generativelanguage.googleapis.com/v1beta/openai",
        model: "gemini-3.1-flash-lite",
        // Google pide no bajarla de 1.0 en Gemini 3: puede repetirse sin fin o empeorar.
        temperature: "",
        extra_body: r#"{"reasoning_effort":"minimal"}"#,
        note: "Gratis con límites. En el plan gratuito, Google puede usar los textos para mejorar \
               sus productos.",
        api_key_url: Some("https://aistudio.google.com/apikey"),
        requires_api_key: true,
    },
    OpenAiTemplate {
        id: "vaaya",
        name: "Vaaya",
        base_url: "https://vaaya.ai/api/llm/v1",
        model: "google/gemma-4-26b-a4b-it:free",
        temperature: LOW_TEMPERATURE,
        extra_body: "",
        note: "Gratis con límites. Pide una cuenta de GitHub.",
        api_key_url: Some("https://vaaya.ai/free-llm-api/key"),
        requires_api_key: true,
    },
    OpenAiTemplate {
        id: "cerebras",
        name: "Cerebras",
        base_url: "https://api.cerebras.ai/v1",
        model: "gpt-oss-120b",
        temperature: "",
        extra_body: r#"{"reasoning_effort":"low"}"#,
        note: "Prueba con crédito limitado. Pide un método de pago.",
        api_key_url: Some("https://cloud.cerebras.ai/"),
        requires_api_key: true,
    },
    OpenAiTemplate {
        id: "mistral",
        name: "Mistral",
        base_url: "https://api.mistral.ai/v1",
        model: "mistral-small-latest",
        temperature: LOW_TEMPERATURE,
        extra_body: r#"{"reasoning_effort":"none"}"#,
        note: PAID,
        api_key_url: Some("https://console.mistral.ai/api-keys"),
        requires_api_key: true,
    },
    OpenAiTemplate {
        id: "openai",
        name: "OpenAI",
        base_url: DEFAULT_BASE_URL,
        model: "gpt-6-luna",
        // `gpt-6-luna` solo la acepta con el razonamiento apagado (`extra_body`).
        temperature: LOW_TEMPERATURE,
        extra_body: r#"{"reasoning_effort":"none"}"#,
        note: PAID,
        api_key_url: Some("https://platform.openai.com/api-keys"),
        requires_api_key: true,
    },
    OpenAiTemplate {
        id: "ollama",
        name: "Ollama",
        base_url: "http://localhost:11434/v1",
        model: "",
        temperature: "",
        extra_body: "",
        note: LOCAL,
        api_key_url: None,
        requires_api_key: false,
    },
    OpenAiTemplate {
        id: "lm-studio",
        name: "LM Studio",
        base_url: "http://localhost:1234/v1",
        model: "",
        temperature: "",
        extra_body: "",
        note: LOCAL,
        api_key_url: None,
        requires_api_key: false,
    },
    OpenAiTemplate {
        id: "custom",
        name: "Personalizado",
        base_url: "",
        model: "",
        temperature: "",
        extra_body: "",
        note: "Cualquier servidor compatible con OpenAI.",
        api_key_url: None,
        requires_api_key: false,
    },
];

pub fn find_template(id: &str) -> Option<&'static OpenAiTemplate> {
    TEMPLATES.iter().find(|template| template.id == id)
}

/// La plantilla de ese servidor, sin importar los espacios, la `/` final ni las mayúsculas del
/// esquema y del host. «custom» no tiene URL, así que nunca se devuelve.
pub fn template_for_url(base_url: &str) -> Option<&'static OpenAiTemplate> {
    let wanted = normalize_url(base_url)?;
    TEMPLATES
        .iter()
        .find(|template| normalize_url(template.base_url).as_ref() == Some(&wanted))
}

/// `Url` pasa a minúsculas el esquema y el host, y deja la ruta como está.
fn normalize_url(url: &str) -> Option<String> {
    let url = reqwest::Url::parse(url.trim()).ok()?;
    Some(url.as_str().trim_end_matches('/').to_owned())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::collections::BTreeSet;

    use super::*;
    use crate::openai_compat::DESCRIPTOR;

    #[test]
    fn ids_are_unique_kebab_case_and_findable() {
        let ids: BTreeSet<&str> = TEMPLATES.iter().map(|template| template.id).collect();
        assert_eq!(ids.len(), TEMPLATES.len());
        for template in &TEMPLATES {
            assert!(
                template
                    .id
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c == '-'),
                "{}",
                template.id
            );
            assert_eq!(find_template(template.id), Some(template));
        }
        assert_eq!(find_template("otro"), None);
    }

    #[test]
    fn extra_body_is_empty_or_a_json_object() {
        for template in TEMPLATES.iter().filter(|t| !t.extra_body.is_empty()) {
            let parsed: serde_json::Value = serde_json::from_str(template.extra_body).unwrap();
            assert!(parsed.is_object(), "{}", template.id);
        }
    }

    #[test]
    fn templates_with_a_model_build_a_provider() {
        for template in TEMPLATES.iter().filter(|t| !t.model.is_empty()) {
            assert!(
                (DESCRIPTOR.build)(&template.values()).is_ok(),
                "{}",
                template.id
            );
        }
    }

    #[test]
    fn values_skip_the_empty_ones() {
        let keys = |id: &str| -> Vec<String> {
            let values = find_template(id).unwrap().values();
            values.iter().map(|(key, _)| key.to_owned()).collect()
        };
        assert_eq!(keys("groq"), ["base_url", "extra_body", "model"]);
        assert_eq!(keys("vaaya"), ["base_url", "model", "temperature"]);
        assert_eq!(keys("ollama"), ["base_url"]);
        assert!(keys("custom").is_empty());
    }

    #[test]
    fn only_tolerant_models_get_a_low_temperature() {
        let ids: Vec<&str> = TEMPLATES
            .iter()
            .filter(|template| template.values().text("temperature") == Some("0.3"))
            .map(|template| template.id)
            .collect();
        assert_eq!(ids, ["openrouter", "vaaya", "mistral", "openai"]);
    }

    #[test]
    fn templates_are_found_by_url() {
        for template in TEMPLATES.iter().filter(|t| !t.base_url.is_empty()) {
            assert_eq!(template_for_url(template.base_url), Some(template));
        }
        for url in [
            "  https://api.groq.com/openai/v1/  ",
            "HTTPS://API.Groq.COM/openai/v1",
        ] {
            assert_eq!(template_for_url(url).map(|t| t.id), Some("groq"), "{url}");
        }
        // La ruta sí distingue mayúsculas, y otro esquema, puerto o ruta es otro servidor.
        for url in [
            "",
            "   ",
            "no es una url",
            "https://api.groq.com/OpenAI/v1",
            "http://api.groq.com/openai/v1",
            "https://api.groq.com/openai",
            "http://localhost:8080/v1",
        ] {
            assert_eq!(template_for_url(url), None, "{url}");
        }
    }

    #[test]
    fn only_local_and_custom_templates_work_without_a_key() {
        let keyless: Vec<&str> = TEMPLATES
            .iter()
            .filter(|template| !template.requires_api_key)
            .map(|template| template.id)
            .collect();
        assert_eq!(keyless, ["ollama", "lm-studio", "custom"]);
    }
}
