//! Proveedores sin API oficial: servicios gratuitos que usan los propios navegadores. Su
//! protocolo no tiene contrato y puede cambiar; cada módulo anota de dónde sale el que usa.
//! La app los incluye con la feature `unofficial`.

pub mod edge_tts;
pub mod google_web;
pub mod microsoft_edge;

mod clock;
mod gec;
mod http;

use nawisimi_core::tts::TtsProvider;
use nawisimi_core::{ProviderDescriptor, TranslateProvider};

/// Proveedores de traducción de este crate, para el registro de la app.
pub fn translate_providers() -> Vec<ProviderDescriptor<dyn TranslateProvider>> {
    vec![google_web::DESCRIPTOR, microsoft_edge::DESCRIPTOR]
}

/// Proveedores de voz de este crate, para el registro de la app.
pub fn tts_providers() -> Vec<ProviderDescriptor<dyn TtsProvider>> {
    vec![edge_tts::DESCRIPTOR]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registers_every_provider_with_a_stable_id() {
        let ids: Vec<&str> = translate_providers().iter().map(|d| d.id).collect();
        assert_eq!(ids, ["google-web", "microsoft-edge"]);
        let ids: Vec<&str> = tts_providers().iter().map(|d| d.id).collect();
        assert_eq!(ids, ["edge-tts"]);
    }
}
