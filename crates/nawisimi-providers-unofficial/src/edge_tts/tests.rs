use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpListener;
use tokio_tungstenite::accept_hdr_async;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http;

use super::*;
use crate::clock::http_date;

/// Las pruebas con servidor WebSocket local corren de a una. En Windows, con muchas abriéndose a la
/// vez, algunas conexiones a 127.0.0.1 se traban ~10 s y la prueba falla por tiempo de espera
/// (medido: 3 de 6 corridas; en serie, 0). La app real abre una conexión por vez.
static SERIAL: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(|| tokio::sync::Mutex::new(()));

/// Lo que el servidor de prueba recibió en una conexión.
#[derive(Default, Clone)]
struct Seen {
    uri: String,
    headers: HashMap<String, String>,
    messages: Vec<String>,
}

/// Cómo responde el servidor de prueba a cada conexión, en orden.
#[derive(Clone)]
enum Script {
    /// Como el servicio real: `turn.start`, audio en fragmentos, mensaje vacío y `turn.end`.
    Audio(Vec<&'static [u8]>),
    /// Rechaza el saludo del WebSocket con ese estado y, opcionalmente, un `Date`.
    Reject { status: u16, date: Option<String> },
    /// Recibe la petición y cierra sin mandar nada.
    CloseWithoutAudio,
    /// Corta el TCP sin cerrar el WebSocket, como el reset que el servicio real da a veces.
    DropAbruptly,
    /// Manda `turn.end` sin audio.
    TurnEndWithoutAudio,
    /// Manda un mensaje de texto con una ruta que no existe.
    UnknownPath,
    /// Manda algo de audio y cierra sin `turn.end`.
    CutAfterAudio,
}

struct TestServer {
    url: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl TestServer {
    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().expect("candado").clone()
    }

    fn provider(&self) -> EdgeTts {
        EdgeTts::new()
            .with_base_url(&self.url)
            .expect("URL válida")
            .with_retry_delay(Duration::from_millis(1))
    }
}

fn text_frame(path: &str, body: &str) -> Message {
    Message::text(format!(
        "X-RequestId:test\r\nContent-Type:application/json; charset=utf-8\r\nPath:{path}\r\n\r\n{body}"
    ))
}

fn binary_frame(headers: &str, data: &[u8]) -> Message {
    let mut bytes = u16::try_from(headers.len())
        .expect("encabezados cortos")
        .to_be_bytes()
        .to_vec();
    bytes.extend_from_slice(headers.as_bytes());
    bytes.extend_from_slice(data);
    Message::binary(bytes)
}

fn audio_frame(data: &[u8]) -> Message {
    binary_frame(
        "X-RequestId:test\r\nContent-Type:audio/mpeg\r\nX-Timestamp:t\r\nPath:audio\r\n",
        data,
    )
}

async fn serve(scripts: Vec<Script>) -> TestServer {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("puerto libre");
    let url = format!("ws://{}", listener.local_addr().expect("dirección"));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let shared = seen.clone();
    tokio::spawn(async move {
        for script in scripts {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let mut current = Seen::default();
            let captured = Arc::new(Mutex::new(Seen::default()));
            let capture = captured.clone();
            let reject = match &script {
                Script::Reject { status, date } => Some((*status, date.clone())),
                _ => None,
            };
            let handshake = accept_hdr_async(
                stream,
                move |request: &Request, response: Response| -> Result<Response, ErrorResponse> {
                    let mut seen = capture.lock().expect("candado");
                    seen.uri = request.uri().to_string();
                    for (name, value) in request.headers() {
                        seen.headers.insert(
                            name.as_str().to_owned(),
                            value.to_str().unwrap_or_default().to_owned(),
                        );
                    }
                    match reject {
                        None => Ok(response),
                        Some((status, date)) => {
                            let mut builder = http::Response::builder().status(status);
                            if let Some(date) = date {
                                builder = builder.header("Date", date);
                            }
                            Err(builder.body(None).expect("respuesta"))
                        }
                    }
                },
            )
            .await;
            current.uri = captured.lock().expect("candado").uri.clone();
            current.headers = captured.lock().expect("candado").headers.clone();
            let Ok(mut socket) = handshake else {
                shared.lock().expect("candado").push(current);
                continue;
            };
            for _ in 0..2 {
                if let Some(Ok(Message::Text(text))) = socket.next().await {
                    current.messages.push(text.to_string());
                }
            }
            shared.lock().expect("candado").push(current);
            match script {
                Script::Audio(parts) => {
                    let _ = socket.send(text_frame("turn.start", "{}")).await;
                    let _ = socket.send(text_frame("response", "{}")).await;
                    for part in parts {
                        let _ = socket.send(audio_frame(part)).await;
                    }
                    let _ = socket
                        .send(text_frame("audio.metadata", r#"{"Metadata":[]}"#))
                        .await;
                    let _ = socket
                        .send(binary_frame("X-RequestId:test\r\nPath:audio\r\n", b""))
                        .await;
                    let _ = socket.send(text_frame("turn.end", "{}")).await;
                }
                Script::TurnEndWithoutAudio => {
                    let _ = socket.send(text_frame("turn.end", "{}")).await;
                }
                Script::UnknownPath => {
                    let _ = socket.send(text_frame("sorpresa", "{}")).await;
                }
                Script::CutAfterAudio => {
                    let _ = socket.send(audio_frame(b"parcial")).await;
                }
                Script::DropAbruptly => {
                    drop(socket);
                    continue;
                }
                Script::CloseWithoutAudio | Script::Reject { .. } => {}
            }
            let _ = socket.close(None).await;
        }
    });
    TestServer { url, seen }
}

fn audio(parts: &[&'static [u8]]) -> Script {
    Script::Audio(parts.to_vec())
}

fn query_value(uri: &str, key: &str) -> String {
    uri.split_once('?')
        .map(|(_, query)| query)
        .unwrap_or_default()
        .split('&')
        .find_map(|pair| pair.strip_prefix(&format!("{key}=")))
        .unwrap_or_default()
        .to_owned()
}

#[tokio::test]
async fn synthesizes_like_the_real_service() {
    let _serial = SERIAL.lock().await;
    let server = serve(vec![audio(&[b"ID3aaa", b"bbb"])]).await;
    let result = server
        .provider()
        .synthesize("Tom & Jerry <3", Some(Lang::Spanish))
        .await
        .expect("audio");
    assert_eq!(result.content_type, "audio/mpeg");
    assert_eq!(result.bytes, b"ID3aaabbb");

    let seen = server.seen();
    assert_eq!(seen.len(), 1);
    let connection = &seen[0];
    assert!(
        connection.uri.starts_with("/edge/v1?"),
        "{}",
        connection.uri
    );
    assert_eq!(
        query_value(&connection.uri, "TrustedClientToken"),
        TRUSTED_CLIENT_TOKEN
    );
    assert_eq!(query_value(&connection.uri, "ConnectionId").len(), 32);
    assert_eq!(
        query_value(&connection.uri, "Sec-MS-GEC-Version"),
        "2-143.0.3650.75"
    );
    let now = unix_now();
    let token = query_value(&connection.uri, "Sec-MS-GEC");
    assert!((now - 2..=now + 2).any(|seconds| sec_ms_gec(seconds) == token));
    assert_eq!(connection.headers["origin"], ORIGIN);
    assert!(connection.headers["user-agent"].contains("Edg/"));
    assert!(connection.headers["cookie"].starts_with("muid="));

    assert!(connection.messages[0].contains("Path:speech.config"));
    assert!(connection.messages[0].contains("audio-24khz-48kbitrate-mono-mp3"));
    assert!(connection.messages[1].contains("Path:ssml"));
    assert!(connection.messages[1].contains("Content-Type:application/ssml+xml"));
    assert!(connection.messages[1].contains("<voice name='es-MX-DaliaNeural'>"));
    assert!(connection.messages[1].contains("Tom &amp; Jerry &lt;3"));
    // El `X-Timestamp` del SSML lleva la «Z» que agrega Edge.
    assert!(connection.messages[1].contains("(Coordinated Universal Time)Z\r\n"));
}

#[tokio::test]
async fn the_user_voice_only_applies_to_its_own_language() {
    let _serial = SERIAL.lock().await;
    let server = serve(vec![audio(&[b"a"]), audio(&[b"b"]), audio(&[b"c"])]).await;
    let provider = server
        .provider()
        .with_voice("es-MX-JorgeNeural")
        .expect("voz válida");
    for lang in [Some(Lang::Spanish), Some(Lang::English), None] {
        provider.synthesize("hola", lang).await.expect("audio");
    }
    let voices: Vec<bool> = server
        .seen()
        .iter()
        .zip(["es-MX-JorgeNeural", "en-US-AriaNeural", "es-MX-JorgeNeural"])
        .map(|(seen, voice)| seen.messages[1].contains(&format!("<voice name='{voice}'>")))
        .collect();
    assert_eq!(voices, [true, true, true]);
}

#[test]
fn rejects_voice_names_that_could_break_the_ssml() {
    for voice in ["", "es-MX' onload='x", "es MX", "<voz>", &"a".repeat(65)] {
        assert!(
            matches!(
                EdgeTts::new().with_voice(voice),
                Err(ProviderError::Config(_))
            ),
            "{voice}"
        );
    }
}

#[test]
fn rejects_invalid_base_urls() {
    for url in ["https://x", "ws://", "wss:///ruta", "localhost"] {
        assert!(EdgeTts::new().with_base_url(url).is_err(), "{url}");
    }
}

#[test]
fn every_language_has_a_voice_of_its_own_language() {
    let provider = EdgeTts::new();
    for lang in Lang::ALL {
        assert!(provider.supports(lang), "{lang}");
        let voice = table_voice(lang).expect("voz");
        assert_eq!(voice_lang(voice), Some(lang), "{voice}");
        assert!(voice.ends_with("Neural"));
    }
    assert_eq!(table_voice(Lang::Spanish), Some("es-MX-DaliaNeural"));
    assert_eq!(table_voice(Lang::English), Some("en-US-AriaNeural"));
}

#[tokio::test]
async fn corrects_the_clock_after_a_403_and_retries_once() {
    let _serial = SERIAL.lock().await;
    let ahead = unix_now() + 3_600;
    let server = serve(vec![
        Script::Reject {
            status: 403,
            date: Some(http_date(ahead)),
        },
        audio(&[b"ok"]),
    ])
    .await;
    let result = server
        .provider()
        .synthesize("hola", Some(Lang::Spanish))
        .await
        .expect("audio");
    assert_eq!(result.bytes, b"ok");
    let seen = server.seen();
    assert_eq!(seen.len(), 2);
    let first = query_value(&seen[0].uri, "Sec-MS-GEC");
    let second = query_value(&seen[1].uri, "Sec-MS-GEC");
    assert_ne!(
        first, second,
        "el segundo intento debe usar la hora del servidor"
    );
    assert!((ahead - 3..=ahead + 3).any(|seconds| sec_ms_gec(seconds) == second));
}

#[tokio::test]
async fn a_second_403_or_one_without_date_is_an_error() {
    let _serial = SERIAL.lock().await;
    let date = Some(http_date(unix_now() + 3_600));
    let server = serve(vec![
        Script::Reject {
            status: 403,
            date: date.clone(),
        },
        Script::Reject { status: 403, date },
    ])
    .await;
    let error = server
        .provider()
        .synthesize("hola", None)
        .await
        .expect_err("debe fallar");
    assert!(
        matches!(error, ProviderError::Api { status: 403, .. }),
        "{error:?}"
    );
    assert_eq!(server.seen().len(), 2);

    let server = serve(vec![Script::Reject {
        status: 403,
        date: None,
    }])
    .await;
    let error = server
        .provider()
        .synthesize("hola", None)
        .await
        .expect_err("debe fallar");
    assert!(
        matches!(error, ProviderError::Api { status: 403, .. }),
        "{error:?}"
    );
    assert_eq!(server.seen().len(), 1);
}

#[tokio::test]
async fn maps_429_and_other_statuses() {
    let _serial = SERIAL.lock().await;
    let server = serve(vec![
        Script::Reject {
            status: 429,
            date: None,
        },
        Script::Reject {
            status: 503,
            date: None,
        },
    ])
    .await;
    let provider = server.provider();
    assert_eq!(
        provider.synthesize("hola", None).await,
        Err(ProviderError::RateLimited).map(|()| unreachable_audio())
    );
    let error = provider
        .synthesize("hola", None)
        .await
        .expect_err("debe fallar");
    assert!(
        matches!(error, ProviderError::Api { status: 503, .. }),
        "{error:?}"
    );
}

/// Solo para comparar el `Err`: `Audio` no tiene un valor natural que poner del lado `Ok`.
fn unreachable_audio() -> Audio {
    Audio {
        bytes: Vec::new(),
        content_type: String::new(),
    }
}

#[tokio::test]
async fn retries_when_the_service_closes_before_sending_audio() {
    let _serial = SERIAL.lock().await;
    let server = serve(vec![Script::CloseWithoutAudio, audio(&[b"ok"])]).await;
    let result = server
        .provider()
        .synthesize("hola", None)
        .await
        .expect("audio");
    assert_eq!(result.bytes, b"ok");
    assert_eq!(server.seen().len(), 2);
}

#[tokio::test]
async fn retries_when_the_connection_is_reset_before_any_audio() {
    let _serial = SERIAL.lock().await;
    let server = serve(vec![Script::DropAbruptly, audio(&[b"ok"])]).await;
    let result = server
        .provider()
        .synthesize("hola", None)
        .await
        .expect("audio");
    assert_eq!(result.bytes, b"ok");
    assert_eq!(server.seen().len(), 2);
}

#[tokio::test]
async fn gives_up_after_the_retries_and_never_leaks_the_text() {
    let _serial = SERIAL.lock().await;
    let server = serve(vec![Script::CloseWithoutAudio; 3]).await;
    let error = server
        .provider()
        .synthesize("clave-secreta", None)
        .await
        .expect_err("debe fallar");
    assert!(matches!(error, ProviderError::Network(_)), "{error:?}");
    assert!(!error.to_string().contains("clave-secreta"));
    assert_eq!(server.seen().len(), 3);
}

#[tokio::test]
async fn audio_cut_halfway_is_an_error_without_retry() {
    let _serial = SERIAL.lock().await;
    let server = serve(vec![Script::CutAfterAudio, audio(&[b"no se usa"])]).await;
    let error = server
        .provider()
        .synthesize("hola", None)
        .await
        .expect_err("debe fallar");
    assert!(
        error.to_string().contains("antes de terminar el audio"),
        "{error}"
    );
    assert_eq!(server.seen().len(), 1);
}

#[tokio::test]
async fn turn_end_without_audio_and_unknown_paths_are_invalid_responses() {
    let _serial = SERIAL.lock().await;
    for script in [Script::TurnEndWithoutAudio, Script::UnknownPath] {
        let server = serve(vec![script]).await;
        let error = server
            .provider()
            .synthesize("clave-secreta", None)
            .await
            .expect_err("debe fallar");
        assert!(
            matches!(error, ProviderError::InvalidResponse(_)),
            "{error:?}"
        );
        assert!(!error.to_string().contains("clave-secreta"));
    }
}

#[tokio::test]
async fn long_text_goes_in_several_connections_and_the_audio_is_joined() {
    let _serial = SERIAL.lock().await;
    let server = serve(vec![audio(&[b"AAA"]), audio(&[b"BBB"])]).await;
    let text = "palabra ".repeat(1_000);
    let result = server
        .provider()
        .synthesize(&text, Some(Lang::Spanish))
        .await
        .expect("audio");
    assert_eq!(result.bytes, b"AAABBB");
    assert_eq!(server.seen().len(), 2);
}

#[tokio::test]
async fn empty_text_and_connection_failures_are_reported() {
    let _serial = SERIAL.lock().await;
    let provider = EdgeTts::new()
        .with_base_url("ws://127.0.0.1:9")
        .expect("URL válida");
    assert!(matches!(
        provider.synthesize(" \n\u{b} ", None).await,
        Err(ProviderError::Config(_))
    ));
    let error = provider
        .synthesize("hola", None)
        .await
        .expect_err("nadie escucha");
    assert!(matches!(error, ProviderError::Network(_)), "{error:?}");
}

#[test]
fn escapes_xml_and_replaces_control_characters() {
    assert_eq!(
        escape_for_ssml("a&b <c> d\u{b}e\u{0}f\tg\nh"),
        "a&amp;b &lt;c&gt; d e f\tg\nh"
    );
    // U+FFFE y U+FFFF no son válidos en XML 1.0.
    assert_eq!(escape_for_ssml("a\u{fffe}b\u{ffff}c"), "a b c");
}

#[test]
fn splits_text_on_whitespace_without_losing_words() {
    let text = "uno dos tres\ncuatro cinco seis";
    let chunks = split_text(text, 14).expect("división");
    assert_eq!(chunks, ["uno dos tres", "cuatro cinco", "seis"]);
    assert_eq!(split_text("corto", 4096).expect("división"), ["corto"]);
    assert!(split_text("  \n ", 4096).expect("división").is_empty());
}

#[test]
fn never_splits_inside_a_character_or_an_entity() {
    // 3 bytes por carácter y ningún espacio: se corta en un límite de carácter.
    let text = "あ".repeat(3_000);
    let chunks = split_text(&text, MAX_CHUNK_BYTES).expect("división");
    assert!(chunks.iter().all(|chunk| chunk.len() <= MAX_CHUNK_BYTES));
    assert_eq!(chunks.concat(), text);

    // Sin espacios, el corte caería dentro de `&amp;`.
    let text = format!("{}&amp;{}", "a".repeat(9), "b".repeat(20));
    let chunks = split_text(&text, 12).expect("división");
    assert!(chunks.iter().all(|chunk| chunk.len() <= 12));
    assert!(
        chunks
            .iter()
            .all(|chunk| chunk.matches('&').count() == chunk.matches(';').count())
    );
    assert_eq!(chunks.concat(), text);
}

/// Comprueba lo que todo corte debe cumplir: bloques dentro del límite, sin entidades partidas y
/// sin perder ni duplicar texto (los bloques se separan por espacios o saltos que se recortan).
fn assert_clean_split(text: &str, max: usize) -> Vec<String> {
    let chunks = split_text(text, max).expect("división");
    assert!(chunks.iter().all(|chunk| chunk.len() <= max));
    assert!(
        chunks
            .iter()
            .all(|chunk| chunk.matches('&').count() == chunk.matches(';').count())
    );
    let squash = |text: &str| text.split_whitespace().collect::<String>();
    assert_eq!(squash(&chunks.concat()), squash(text));
    chunks
}

#[test]
fn splits_japanese_without_spaces_at_sentence_ends() {
    let sentence = "これはテストです。";
    let text = sentence.repeat(500);
    assert!(text.len() > MAX_CHUNK_BYTES * 2);
    let chunks = assert_clean_split(&text, MAX_CHUNK_BYTES);
    assert!(chunks.len() >= 2);
    // Cada bloque termina en un fin de frase, salvo el último, que es el resto.
    assert!(chunks.iter().all(|chunk| chunk.ends_with('。')));
    assert_eq!(chunks.concat(), text);
}

#[test]
fn splits_escaped_angle_brackets_without_spaces() {
    // "<" se escapa a "&lt;": 4 bytes sin un solo espacio. Con límites que caen en medio de la
    // entidad el corte retrocede hasta su inicio.
    let text = escape_for_ssml(&"<".repeat(3_000));
    for max in [MAX_CHUNK_BYTES, 4_098, 4_099, 11] {
        let chunks = assert_clean_split(&text, max);
        assert_eq!(chunks.concat(), text, "max {max}");
    }
}

#[test]
fn ignores_a_line_break_in_the_first_half_of_the_window() {
    let text = format!("a\n{}", "b".repeat(8_000));
    let chunks = assert_clean_split(&text, MAX_CHUNK_BYTES);
    // Antes salía un bloque de 1 byte ("a") y otro con el resto.
    assert!(chunks[0].len() > MAX_CHUNK_BYTES / 2, "{}", chunks[0].len());
}

#[test]
fn prefers_the_line_break_then_the_sentence_end_then_a_space() {
    // Los tres cortes caen en la segunda mitad de la ventana de 40 bytes.
    let line = format!("{} fin. otra frase\nresto", "x".repeat(20));
    assert_eq!(
        split_text(&line, 40).expect("división"),
        [
            format!("{} fin. otra frase", "x".repeat(20)),
            "resto".into()
        ]
    );
    let sentence = format!("{} fin. otra frase larga", "x".repeat(20));
    assert_eq!(
        split_text(&sentence, 36).expect("división"),
        [
            format!("{} fin.", "x".repeat(20)),
            "otra frase larga".into()
        ]
    );
    let space = format!("{} uno dos tres cuatro", "x".repeat(20));
    assert_eq!(
        split_text(&space, 36).expect("división"),
        [format!("{} uno dos tres", "x".repeat(20)), "cuatro".into()]
    );
}

#[test]
fn a_dot_inside_a_number_is_not_a_sentence_end() {
    let text = format!("{}3.14159265358979", "x".repeat(10));
    let chunks = assert_clean_split(&text, 14);
    assert!(chunks.iter().all(|chunk| chunk.len() <= 14));
    assert_eq!(chunks.concat(), text);
}

#[test]
fn parses_binary_messages() {
    let frame = |headers: &str, data: &[u8]| {
        let mut bytes = u16::try_from(headers.len())
            .expect("corto")
            .to_be_bytes()
            .to_vec();
        bytes.extend_from_slice(headers.as_bytes());
        bytes.extend_from_slice(data);
        bytes
    };
    let audio = frame("Path:audio\r\nContent-Type:audio/mpeg\r\n", b"xyz");
    assert_eq!(audio_payload(&audio), Ok(Some(&b"xyz"[..])));
    assert_eq!(audio_payload(&frame("Path:audio\r\n", b"")), Ok(None));
    for invalid in [
        vec![],
        vec![0],
        vec![0, 9, b'x'],
        frame("Path:otro\r\nContent-Type:audio/mpeg\r\n", b"x"),
        frame("Path:audio\r\nContent-Type:audio/mpeg\r\n", b""),
        frame("Path:audio\r\nContent-Type:audio/wav\r\n", b"x"),
        frame("Path:audio\r\n", b"x"),
    ] {
        assert!(
            matches!(
                audio_payload(&invalid),
                Err(ProviderError::InvalidResponse(_))
            ),
            "{invalid:?}"
        );
    }
}

#[test]
fn reads_the_path_of_text_messages() {
    assert_eq!(
        text_path("X-RequestId:1\r\nPath:turn.end\r\n\r\n{}"),
        Ok("turn.end")
    );
    assert!(text_path("sin separador").is_err());
    assert!(text_path("X:1\r\n\r\n{}").is_err());
}

#[test]
fn descriptor_builds_with_and_without_options() {
    let schema = (DESCRIPTOR.settings_schema)();
    let keys: Vec<&str> = schema.fields.iter().map(|field| field.key).collect();
    assert_eq!(keys, ["voice", "base_url"]);
    assert!(schema.fields.iter().all(|field| !field.required));
    assert!((DESCRIPTOR.build)(&DESCRIPTOR.values_with_defaults([])).is_ok());
    let text = |value: &str| nawisimi_core::settings_schema::SettingValue::Text(value.into());
    let valid = DESCRIPTOR.values_with_defaults([
        ("voice".to_owned(), text("es-MX-JorgeNeural")),
        ("base_url".to_owned(), text("ws://127.0.0.1:1")),
    ]);
    assert!((DESCRIPTOR.build)(&valid).is_ok());
    let invalid = DESCRIPTOR.values_with_defaults([("voice".to_owned(), text("x y"))]);
    assert!(matches!(
        (DESCRIPTOR.build)(&invalid),
        Err(ProviderError::Config(_))
    ));
}

/// Contra el servicio real. Se corre a mano: `cargo test -p nawisimi-providers-unofficial -- --ignored`.
#[tokio::test]
#[ignore = "llama al servicio real de Edge"]
async fn real_service_synthesizes_spanish() {
    let result = EdgeTts::new()
        .synthesize(
            "Hola, esto es una prueba de lectura en voz alta.",
            Some(Lang::Spanish),
        )
        .await
        .expect("audio");
    println!("{} bytes de {}", result.bytes.len(), result.content_type);
    assert_eq!(result.content_type, "audio/mpeg");
    assert!(result.bytes.len() > 5_000, "{} bytes", result.bytes.len());
    // MP3 con etiqueta ID3 o con el sincronismo de cuadro (0xFF 0xFx).
    assert!(
        result.bytes.starts_with(b"ID3")
            || (result.bytes[0] == 0xFF && result.bytes[1] & 0xE0 == 0xE0),
        "{:?}",
        &result.bytes[..4]
    );
}

/// Comprueba que cada voz de la tabla existe hoy en el servicio.
#[tokio::test]
#[ignore = "llama 20 veces al servicio real de Edge"]
async fn real_service_has_every_voice_in_the_table() {
    let provider = EdgeTts::new();
    let mut failures = Vec::new();
    for lang in Lang::ALL {
        match provider.synthesize("Hola", Some(lang)).await {
            Ok(audio) if audio.bytes.len() > 500 => {}
            Ok(audio) => failures.push(format!("{lang}: solo {} bytes", audio.bytes.len())),
            Err(error) => failures.push(format!("{lang}: {error}")),
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
