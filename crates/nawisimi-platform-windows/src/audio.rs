//! Reproducción de audio con `MediaPlayer` de WinRT como `AudioOutput`. Decodifica lo que traiga
//! Windows (WAV de la voz de Windows, MP3 de Edge TTS) sin dependencias extra. Sin `unsafe`.

use std::sync::{Mutex, PoisonError};

use nawisimi_core::ProviderError;
use nawisimi_core::tts::{Audio, AudioOutput};
use windows::Media::Core::MediaSource;
use windows::Media::Playback::{MediaPlaybackState, MediaPlayer};
use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream};
use windows::core::HSTRING;

/// Un solo reproductor para toda la app: reproducir algo nuevo corta lo anterior.
pub struct MediaPlayerOutput {
    // Se crea al primer uso (tarda ~400 ms); el reproductor debe seguir vivo mientras suena.
    player: Mutex<Option<MediaPlayer>>,
}

impl MediaPlayerOutput {
    /// `const` para poder guardarlo en un `static`.
    pub const fn new() -> Self {
        Self {
            player: Mutex::new(None),
        }
    }

    fn start(&self, audio: &Audio) -> windows::core::Result<()> {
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
        player.Play()
    }
}

impl AudioOutput for MediaPlayerOutput {
    /// Bloquea mientras copia el audio al reproductor (unos ms; la primera vez, ~400 ms por crear
    /// el reproductor), pero no espera a que termine de sonar.
    fn play(&self, audio: &Audio) -> Result<(), ProviderError> {
        self.start(audio).map_err(|error| {
            ProviderError::System(format!(
                "no se pudo reproducir el audio: {}",
                error.message()
            ))
        })
    }

    fn stop(&self) {
        if let Some(player) = self
            .player
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            // Pausar no puede fallar de forma que importe: si no había nada sonando, no hace nada.
            let _ = player.Pause();
        }
    }

    fn is_playing(&self) -> bool {
        self.player
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .and_then(|player| player.PlaybackSession().ok())
            .and_then(|session| session.PlaybackState().ok())
            == Some(MediaPlaybackState::Playing)
    }
}

impl Default for MediaPlayerOutput {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_player_is_not_playing_and_stop_is_harmless() {
        let output = MediaPlayerOutput::new();
        assert!(!output.is_playing());
        output.stop();
        assert!(!output.is_playing());
    }

    /// Un WAV de 0,1 s de silencio, mono de 8 bits a 8 kHz.
    fn silent_wav() -> Audio {
        let samples = 800u32;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + samples).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
        bytes.extend_from_slice(&1u16.to_le_bytes()); // mono
        bytes.extend_from_slice(&8000u32.to_le_bytes());
        bytes.extend_from_slice(&8000u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&8u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&samples.to_le_bytes());
        bytes.resize(bytes.len() + samples as usize, 128);
        Audio {
            bytes,
            content_type: "audio/wav".into(),
        }
    }

    /// Ignorada en la CI: necesita un dispositivo de audio. El WAV es silencio, no se oye nada.
    #[test]
    #[ignore]
    fn plays_and_stops() {
        let output = MediaPlayerOutput::new();
        assert_eq!(output.play(&silent_wav()), Ok(()));
        output.stop();
        assert!(!output.is_playing());
    }
}
