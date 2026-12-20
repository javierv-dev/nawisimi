//! Lectura en voz alta con la voz de Windows. En la fase 2 pasa a `TtsProvider` + `AudioOutput`.

use std::thread;
use std::time::{Duration, Instant};

use tikray_platform_windows::audio::Player;
use tikray_platform_windows::speech;

static PLAYER: Player = Player::new();

/// Sintetiza y reproduce `text` en un hilo aparte; corta lo que estuviera sonando. Si falla, pasa
/// el mensaje a `on_error`. La consola informa tiempos y largos, nunca el texto.
pub fn speak(text: String, on_error: impl FnOnce(String) + Send + 'static) {
    PLAYER.stop();
    thread::spawn(move || {
        let start = Instant::now();
        let speech = match speech::synthesize(&text, None) {
            Ok(speech) => speech,
            Err(error) => {
                eprintln!("[voz] {error}");
                on_error(error.to_string());
                return;
            }
        };
        let synthesized = start.elapsed();
        if let Err(error) = PLAYER.play(&speech.audio) {
            eprintln!("[voz] {error}");
            on_error(error.to_string());
            return;
        }
        // Hasta que MediaPlayer informa que suena: es la espera que nota el usuario.
        while !PLAYER.is_playing() && start.elapsed() < Duration::from_secs(3) {
            thread::sleep(Duration::from_millis(5));
        }
        eprintln!(
            "[voz] {}, {} caracteres, {} KB {}, síntesis {:.0} ms, suena a los {:.0} ms",
            speech.voice,
            text.chars().count(),
            speech.audio.bytes.len() / 1024,
            speech.audio.content_type,
            synthesized.as_secs_f64() * 1000.0,
            start.elapsed().as_secs_f64() * 1000.0,
        );
    });
}
