use crate::{Lang, ProviderError};

/// Audio codificado, como lo entrega un sintetizador.
#[derive(Clone, PartialEq, Eq)]
pub struct Audio {
    pub bytes: Vec<u8>,
    /// Tipo MIME: `audio/wav` (voz de Windows), `audio/mpeg` (Edge TTS)…
    pub content_type: String,
}

impl std::fmt::Debug for Audio {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Audio({}, {} bytes)",
            self.content_type,
            self.bytes.len()
        )
    }
}

#[async_trait::async_trait]
pub trait TtsProvider: Send + Sync {
    fn id(&self) -> &'static str;
    fn display_name(&self) -> &str;

    /// Si tiene voz para `lang`. La interfaz lo usa para avisar antes de intentar leer.
    fn supports(&self, _lang: Lang) -> bool {
        true
    }

    /// Devuelve audio; reproducirlo es trabajo de `AudioOutput`. Con `lang`, usa una voz de ese
    /// idioma o falla con `ProviderError::NotInstalled` o `UnsupportedLang`; sin él, la voz por
    /// defecto.
    async fn synthesize(&self, text: &str, lang: Option<Lang>) -> Result<Audio, ProviderError>;
}

/// Reproduce audio. Un solo reproductor para toda la app: reproducir algo nuevo corta lo anterior.
pub trait AudioOutput: Send + Sync {
    /// Empieza a reproducir y vuelve sin esperar a que termine.
    fn play(&self, audio: &Audio) -> Result<(), ProviderError>;
    fn stop(&self);
    /// Para que la interfaz alterne entre "Leer" y "Detener".
    fn is_playing(&self) -> bool;
}
