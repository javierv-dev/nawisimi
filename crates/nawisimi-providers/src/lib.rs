//! Proveedores oficiales: DeepL y uno compatible con la API de chat de OpenAI.
//!
//! La app no crea los proveedores a mano: pide [`translate_providers`], arma el formulario de cada
//! uno con su esquema y los crea con `build` a partir de los valores guardados.
//!
//! # Proxy
//!
//! El proxy es uno solo para toda la app (`AppConfig.proxy`, en `nawisimi-storage`) y ningún esquema
//! lo declara: un campo `Url` del esquema se escribiría en claro en el `config.toml`. Antes de
//! llamar a `build`, la app agrega a los valores de cada proveedor de red la clave `proxy_url` con
//! esa URL (si hay); los proveedores la leen de ahí. Las peticiones a `localhost`, `127.0.0.1` y
//! `::1` nunca pasan por el proxy.

pub mod deepl;
pub mod http;
pub mod openai_compat;
pub mod openai_templates;
mod sse;

use nawisimi_core::settings_schema::{SettingsSchema, SettingsValues};
use nawisimi_core::{ProviderDescriptor, ProviderError, TranslateProvider};

pub use deepl::DeepL;
pub use openai_compat::{OpenAiCompat, OpenAiCompatConfig, OpenAiCompatOptions};

/// Los proveedores de traducción de este crate, en el orden en que se ofrecen al usuario.
pub fn translate_providers() -> Vec<ProviderDescriptor<dyn TranslateProvider>> {
    vec![deepl::DESCRIPTOR, openai_compat::DESCRIPTOR]
}

/// Falla con `ProviderError::Config` si falta algún campo obligatorio del esquema. Nombra las
/// claves, nunca los valores.
pub(crate) fn ensure_complete(
    values: &SettingsValues,
    schema: &SettingsSchema,
) -> Result<(), ProviderError> {
    let missing = values.missing(schema);
    if missing.is_empty() {
        return Ok(());
    }
    Err(ProviderError::Config(format!(
        "faltan campos obligatorios: {}",
        missing.join(", ")
    )))
}

#[cfg(test)]
mod tests {
    use nawisimi_core::settings_schema::FieldKind;

    use super::*;

    #[test]
    fn ids_are_unique_stable_and_kebab_case() {
        let ids: Vec<&str> = translate_providers().iter().map(|d| d.id).collect();
        assert_eq!(ids, ["deepl", "openai-compat"]);
        for id in ids {
            assert!(
                id.chars().all(|c| c.is_ascii_lowercase() || c == '-'),
                "{id}"
            );
        }
    }

    #[test]
    fn every_api_key_is_a_secret_field() {
        // Si no fuera `Secret`, la key terminaría en el `config.toml`.
        for descriptor in translate_providers() {
            let schema = (descriptor.settings_schema)();
            let api_key = schema.fields.iter().find(|field| field.key == "api_key");
            assert_eq!(
                api_key.map(|field| &field.kind),
                Some(&FieldKind::Secret),
                "{}",
                descriptor.id
            );
        }
    }
}
