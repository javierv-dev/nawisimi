//! Lista de proveedores compilados en el binario. Agregar un servicio es sumar su descriptor aquí.

use std::sync::Arc;

use nawisimi_core::settings_schema::SettingsSchema;
use nawisimi_core::tts::TtsProvider;
use nawisimi_core::{ProviderDescriptor, TranslateProvider};
use nawisimi_platform_windows::speech::{self, WindowsSpeech};

/// Servicios de traducción, en el orden en que se ofrecen en la configuración. Los gratuitos van
/// primero: funcionan sin API key.
pub fn translate_descriptors() -> Vec<ProviderDescriptor<dyn TranslateProvider>> {
    let mut list = Vec::new();
    #[cfg(feature = "unofficial")]
    list.extend(nawisimi_providers_unofficial::translate_providers());
    list.extend(nawisimi_providers::translate_providers());
    list
}

/// Voces para "Leer". La de Windows siempre está; la de Edge suena más natural pero necesita red.
pub fn tts_descriptors() -> Vec<ProviderDescriptor<dyn TtsProvider>> {
    let mut list = Vec::new();
    #[cfg(feature = "unofficial")]
    list.extend(nawisimi_providers_unofficial::tts_providers());
    list.push(WINDOWS_SPEECH);
    list
}

pub const WINDOWS_SPEECH: ProviderDescriptor<dyn TtsProvider> = ProviderDescriptor {
    id: speech::ID,
    display_name: "Windows",
    settings_schema: SettingsSchema::default,
    build: |_| Ok(Arc::new(WindowsSpeech::new())),
};

pub fn find_translate(id: &str) -> Option<ProviderDescriptor<dyn TranslateProvider>> {
    translate_descriptors()
        .into_iter()
        .find(|descriptor| descriptor.id == id)
}

pub fn find_tts(id: &str) -> Option<ProviderDescriptor<dyn TtsProvider>> {
    tts_descriptors()
        .into_iter()
        .find(|descriptor| descriptor.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique() {
        let mut ids: Vec<&str> = translate_descriptors().iter().map(|d| d.id).collect();
        ids.extend(tts_descriptors().iter().map(|d| d.id));
        let count = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), count, "{ids:?}");
    }

    #[cfg(feature = "unofficial")]
    #[test]
    fn default_config_providers_exist() {
        let config = nawisimi_storage::AppConfig::default();
        for id in &config.enabled_providers {
            assert!(find_translate(id).is_some(), "{id}");
        }
        assert!(find_tts(&config.tts_provider).is_some());
    }
}
