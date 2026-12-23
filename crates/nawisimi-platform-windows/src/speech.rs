//! Voz de Windows (`Windows.Media.SpeechSynthesis`) como `TtsProvider`.
//!
//! Solo hay voces para los idiomas cuyo paquete de voz está instalado. Sin `unsafe`.
//!
//! Como en el OCR, la espera de WinRT (`join`) bloquea: `synthesize` la hace en `spawn_blocking` y
//! `synthesize_blocking` queda para quien tenga su propio hilo. `synthesize` solo se puede llamar
//! dentro de un runtime de tokio.

use nawisimi_core::tts::{Audio, TtsProvider};
use nawisimi_core::{Component, Lang, ProviderError};
use windows::Media::SpeechSynthesis::{SpeechSynthesizer, VoiceInformation};
use windows::Storage::Streams::DataReader;
use windows::core::HSTRING;

use crate::utf8;

/// Id estable: está guardado en la configuración y el historial.
pub const ID: &str = "windows-speech";

/// Audio sintetizado y el nombre de la voz que se usó (para los logs de la app).
pub struct Speech {
    pub audio: Audio,
    pub voice: String,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct WindowsSpeech;

impl WindowsSpeech {
    pub const fn new() -> Self {
        Self
    }

    /// Lo mismo que `TtsProvider::synthesize`, pero bloqueando el hilo que llama y diciendo qué
    /// voz se usó. No usar desde el hilo de la UI. No necesita un runtime de tokio.
    pub fn synthesize_blocking(
        &self,
        text: &str,
        lang: Option<Lang>,
    ) -> Result<Speech, ProviderError> {
        let synthesizer = SpeechSynthesizer::new().map_err(system)?;
        if let Some(lang) = lang {
            let voice = find_voice(lang)?.ok_or(ProviderError::NotInstalled {
                component: Component::Voice,
                lang: Some(lang),
            })?;
            synthesizer.SetVoice(&voice).map_err(system)?;
        }
        let voice = synthesizer
            .Voice()
            .and_then(|voice| voice.DisplayName())
            .map(|name| utf8(&name))
            .map_err(system)?;

        let stream = synthesizer
            .SynthesizeTextToStreamAsync(&HSTRING::from(text))
            .and_then(|operation| operation.join())
            .map_err(system)?;
        let size = u32::try_from(stream.Size().map_err(system)?)
            .map_err(|_| ProviderError::System("el audio supera 4 GB".into()))?;
        let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0).map_err(system)?)
            .map_err(system)?;
        let loaded = reader
            .LoadAsync(size)
            .and_then(|operation| operation.join())
            .map_err(system)?;
        if loaded != size {
            return Err(ProviderError::System(format!(
                "se leyeron {loaded} de {size} bytes de audio"
            )));
        }
        let mut bytes = vec![0u8; size as usize];
        reader.ReadBytes(&mut bytes).map_err(system)?;

        Ok(Speech {
            audio: Audio {
                bytes,
                content_type: utf8(&stream.ContentType().map_err(system)?),
            },
            voice,
        })
    }
}

#[async_trait::async_trait]
impl TtsProvider for WindowsSpeech {
    fn id(&self) -> &'static str {
        ID
    }

    fn display_name(&self) -> &str {
        "Windows Speech"
    }

    fn supports(&self, lang: Lang) -> bool {
        voice_tags()
            .iter()
            .any(|tag| Lang::from_code(tag) == Some(lang))
    }

    /// Debe llamarse dentro de un runtime de tokio, porque usa `spawn_blocking` (sin runtime entra
    /// en pánico). Fuera de uno, usar `synthesize_blocking`.
    ///
    /// Cancelar descartando el future no detiene la síntesis que ya empezó; solo se ignora su
    /// resultado.
    async fn synthesize(&self, text: &str, lang: Option<Lang>) -> Result<Audio, ProviderError> {
        let text = text.to_owned();
        let provider = *self;
        tokio::task::spawn_blocking(move || provider.synthesize_blocking(&text, lang))
            .await
            .map_err(|error| ProviderError::System(format!("falló la tarea de la voz: {error}")))?
            .map(|speech| speech.audio)
    }
}

fn system(error: windows::core::Error) -> ProviderError {
    ProviderError::System(error.message())
}

/// Etiquetas BCP-47 de las voces instaladas. Vacío si Windows falla.
fn voice_tags() -> Vec<String> {
    let Ok(voices) = SpeechSynthesizer::AllVoices() else {
        return Vec::new();
    };
    voices
        .into_iter()
        .filter_map(|voice| voice.Language().ok())
        .map(|tag| utf8(&tag))
        .collect()
}

/// Una voz de `lang`: la predeterminada de Windows si ya habla ese idioma (es la que el usuario
/// eligió) y, si no, la primera instalada.
fn find_voice(lang: Lang) -> Result<Option<VoiceInformation>, ProviderError> {
    let voices: Vec<VoiceInformation> = SpeechSynthesizer::AllVoices()
        .map_err(system)?
        .into_iter()
        .collect();
    let tags: Vec<String> = voices
        .iter()
        .map(|voice| voice.Language().map(|tag| utf8(&tag)))
        .collect::<Result<_, _>>()
        .map_err(system)?;
    let default_tag = SpeechSynthesizer::DefaultVoice()
        .and_then(|voice| voice.Language())
        .ok()
        .map(|tag| utf8(&tag));
    Ok(pick_voice(&tags, default_tag.as_deref(), lang)
        .and_then(|index| voices.into_iter().nth(index)))
}

/// Índice de la voz a usar entre las que tienen estas etiquetas.
fn pick_voice(tags: &[String], default_tag: Option<&str>, lang: Lang) -> Option<usize> {
    let matches = |tag: &str| Lang::from_code(tag) == Some(lang);
    let default_index = default_tag
        .filter(|tag| matches(tag))
        .and_then(|default| tags.iter().position(|tag| tag == default));
    default_index.or_else(|| tags.iter().position(|tag| matches(tag)))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn tags(list: &[&str]) -> Vec<String> {
        list.iter().map(|tag| (*tag).to_owned()).collect()
    }

    #[test]
    fn picks_the_first_voice_of_the_language() {
        let installed = tags(&["en-US", "es-ES", "es-MX"]);
        assert_eq!(pick_voice(&installed, None, Lang::Spanish), Some(1));
        assert_eq!(pick_voice(&installed, None, Lang::English), Some(0));
        assert_eq!(pick_voice(&installed, None, Lang::French), None);
        assert_eq!(pick_voice(&[], None, Lang::English), None);
    }

    #[test]
    fn prefers_the_default_voice_when_it_speaks_the_language() {
        let installed = tags(&["en-US", "es-ES", "es-MX"]);
        assert_eq!(
            pick_voice(&installed, Some("es-MX"), Lang::Spanish),
            Some(2)
        );
        // Si la voz predeterminada es de otro idioma, no cuenta.
        assert_eq!(
            pick_voice(&installed, Some("en-US"), Lang::Spanish),
            Some(1)
        );
    }

    #[test]
    fn provider_identity() {
        assert_eq!(WindowsSpeech::new().id(), "windows-speech");
    }

    /// Ignoradas en la CI: dependen de las voces instaladas. `cargo test -- --ignored` las corre.
    #[test]
    #[ignore]
    fn synthesizes_wav_with_the_default_voice() {
        let speech = WindowsSpeech::new()
            .synthesize_blocking("hola", None)
            .unwrap();
        assert_eq!(speech.audio.content_type, "audio/wav");
        assert!(speech.audio.bytes.starts_with(b"RIFF"));
        assert!(!speech.voice.is_empty());
    }

    #[test]
    #[ignore]
    fn supports_matches_the_installed_voices() {
        let speech = WindowsSpeech::new();
        let installed = voice_tags();
        assert!(!installed.is_empty(), "no hay voces instaladas");
        for lang in Lang::ALL {
            let expected = installed
                .iter()
                .any(|tag| Lang::from_code(tag) == Some(lang));
            assert_eq!(speech.supports(lang), expected);
        }
    }

    #[test]
    #[ignore]
    fn missing_voice_reports_not_installed() {
        let speech = WindowsSpeech::new();
        let missing = Lang::ALL
            .into_iter()
            .find(|lang| !speech.supports(*lang))
            .unwrap();
        assert_eq!(
            speech.synthesize_blocking("x", Some(missing)).err(),
            Some(ProviderError::NotInstalled {
                component: Component::Voice,
                lang: Some(missing)
            })
        );
    }

    #[tokio::test]
    #[ignore]
    async fn synthesizes_through_the_async_trait() {
        let audio = WindowsSpeech::new().synthesize("hola", None).await.unwrap();
        assert!(audio.bytes.starts_with(b"RIFF"));
    }
}
