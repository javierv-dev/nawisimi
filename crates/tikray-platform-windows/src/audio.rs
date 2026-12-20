//! Reproducción de audio con `MediaPlayer` de WinRT. Decodifica lo que traiga Windows (WAV de la voz
//! de Windows, MP3 de Edge TTS) sin dependencias extra.

use std::fmt;
use std::sync::{Mutex, PoisonError};

use windows::Media::Core::MediaSource;
use windows::Media::Playback::{MediaPlaybackState, MediaPlayer};
use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream};
use windows::core::HSTRING;

/// Audio codificado, como lo entrega un sintetizador.
pub struct Audio {
    pub bytes: Vec<u8>,
    /// Tipo MIME: `audio/wav`, `audio/mpeg`…
    pub content_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioError(String);

impl fmt::Display for AudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "no se pudo reproducir el audio: {}", self.0)
    }
}

impl std::error::Error for AudioError {}

impl From<windows::core::Error> for AudioError {
    fn from(error: windows::core::Error) -> Self {
        Self(error.message())
    }
}

/// Un solo reproductor para toda la app: reproducir algo nuevo corta lo anterior.
pub struct Player {
    // Se crea al primer uso; el reproductor debe seguir vivo mientras suena.
    player: Mutex<Option<MediaPlayer>>,
}

impl Player {
    pub const fn new() -> Self {
        Self {
            player: Mutex::new(None),
        }
    }

    /// Empieza a reproducir `audio` y vuelve sin esperar a que termine.
    pub fn play(&self, audio: &Audio) -> Result<(), AudioError> {
        let stream = InMemoryRandomAccessStream::new()?;
        let writer = DataWriter::CreateDataWriter(&stream)?;
        writer.WriteBytes(&audio.bytes)?;
        writer.StoreAsync()?.join()?;
        // Suelta el stream sin cerrarlo: cerrar el writer cerraría también el stream.
        writer.DetachStream()?;
        stream.Seek(0)?;
        let source = MediaSource::CreateFromStream(&stream, &HSTRING::from(&audio.content_type))?;

        let mut slot = self.player.lock().unwrap_or_else(PoisonError::into_inner);
        let player = match slot.as_ref() {
            Some(player) => player.clone(),
            None => slot.insert(MediaPlayer::new()?).clone(),
        };
        player.SetSource(&source)?;
        player.Play()?;
        Ok(())
    }

    pub fn stop(&self) {
        if let Some(player) = self
            .player
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            let _ = player.Pause();
        }
    }

    pub fn is_playing(&self) -> bool {
        self.player
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .and_then(|player| player.PlaybackSession().ok())
            .and_then(|session| session.PlaybackState().ok())
            == Some(MediaPlaybackState::Playing)
    }
}

impl Default for Player {
    fn default() -> Self {
        Self::new()
    }
}
