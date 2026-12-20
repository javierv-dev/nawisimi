//! Voz de Windows (`Windows.Media.SpeechSynthesis`).
//!
//! Solo hay voces para los idiomas cuyo paquete de voz está instalado. Bloquea hasta terminar:
//! llamarlo fuera del hilo de la UI.

use std::fmt;

use windows::Media::SpeechSynthesis::{SpeechSynthesizer, VoiceInformation};
use windows::Storage::Streams::DataReader;
use windows::core::HSTRING;

use crate::audio::Audio;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpeechError {
    /// No hay voz instalada para el idioma pedido (etiqueta BCP-47, por ejemplo `en`).
    NoVoice {
        lang: String,
    },
    Windows(String),
}

impl fmt::Display for SpeechError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoVoice { lang } => write!(
                f,
                "no hay voz instalada para «{lang}»; agrégala en Configuración > Hora e idioma > Voz"
            ),
            Self::Windows(message) => write!(f, "error de la voz de Windows: {message}"),
        }
    }
}

impl std::error::Error for SpeechError {}

impl From<windows::core::Error> for SpeechError {
    fn from(error: windows::core::Error) -> Self {
        Self::Windows(error.message())
    }
}

/// Audio sintetizado y el nombre de la voz que se usó.
pub struct Speech {
    pub audio: Audio,
    pub voice: String,
}

/// Sintetiza `text`. Con `lang` (BCP-47: `en`, `es-MX`) usa una voz de ese idioma; sin él, la voz
/// predeterminada de Windows.
pub fn synthesize(text: &str, lang: Option<&str>) -> Result<Speech, SpeechError> {
    let synthesizer = SpeechSynthesizer::new()?;
    if let Some(lang) = lang {
        let voice = find_voice(lang)?.ok_or_else(|| SpeechError::NoVoice { lang: lang.into() })?;
        synthesizer.SetVoice(&voice)?;
    }
    let voice = String::from_utf16_lossy(&synthesizer.Voice()?.DisplayName()?);

    let stream = synthesizer
        .SynthesizeTextToStreamAsync(&HSTRING::from(text))?
        .join()?;
    let size = u32::try_from(stream.Size()?)
        .map_err(|_| SpeechError::Windows("el audio supera 4 GB".into()))?;
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
    reader.LoadAsync(size)?.join()?;
    let mut bytes = vec![0u8; size as usize];
    reader.ReadBytes(&mut bytes)?;

    Ok(Speech {
        audio: Audio {
            bytes,
            content_type: String::from_utf16_lossy(&stream.ContentType()?),
        },
        voice,
    })
}

/// La primera voz cuyo idioma empieza con `lang`: `es` encuentra `es-MX` y `es-ES`.
fn find_voice(lang: &str) -> Result<Option<VoiceInformation>, SpeechError> {
    let lang = lang.to_ascii_lowercase();
    for voice in SpeechSynthesizer::AllVoices()? {
        let tag = String::from_utf16_lossy(&voice.Language()?).to_ascii_lowercase();
        if tag == lang || tag.starts_with(&format!("{lang}-")) {
            return Ok(Some(voice));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn unknown_language_has_no_voice() {
        assert_eq!(
            synthesize("hola", Some("xx")).err(),
            Some(SpeechError::NoVoice { lang: "xx".into() })
        );
    }

    /// Ignorada en la CI: depende de las voces instaladas. `cargo test -- --ignored` la corre.
    #[test]
    #[ignore]
    fn synthesizes_wav_with_the_default_voice() {
        let speech = synthesize("hola", None).unwrap();
        assert_eq!(speech.audio.content_type, "audio/wav");
        assert!(speech.audio.bytes.starts_with(b"RIFF"));
    }
}
