//! Lectura en voz alta con el servicio de síntesis de Edge ("Leer en voz alta"), sin API key.
//!
//! Protocolo (comprobado en diciembre de 2026): WebSocket a
//! `wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1` con
//! `TrustedClientToken`, `ConnectionId`, `Sec-MS-GEC` (ver `gec.rs`) y `Sec-MS-GEC-Version`
//! en la consulta, y los encabezados `Origin` de la extensión de Edge y `Cookie: muid=…`. El
//! cliente envía `speech.config` y un mensaje `ssml`; el servicio responde con mensajes de texto
//! (`turn.start`, `response`, `audio.metadata`, `turn.end`) y mensajes binarios con audio MP3
//! (24 kHz, 48 kbps): 2 bytes con el largo de los encabezados, los encabezados y los datos.
//! Fuente: https://github.com/rany2/edge-tts (`communicate.py`, `protocol.py`, `drm.py`,
//! `constants.py`, `text.py`). Si el servicio responde 403 al conectar, el reloj local está
//! desfasado: se corrige con el encabezado `Date` de la respuesta y se reintenta una vez.
//! El texto se divide en bloques de 4096 bytes, uno por conexión, igual que edge-tts.
//!
//! Limitación conocida: el WebSocket se abre con `tokio-tungstenite` y no usa el proxy del
//! sistema (las otras peticiones HTTP sí pueden usarlo). Detrás de un proxy obligatorio la
//! conexión falla. Queda pendiente para H6, cuando exista la configuración de proxy global.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tikray_core::settings_schema::{FieldKind, SettingsField, SettingsSchema, SettingsValues};
use tikray_core::tts::{Audio, TtsProvider};
use tikray_core::{Lang, ProviderDescriptor, ProviderError};
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Error as WsError;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;

use crate::clock::{js_date, parse_http_date, unix_now};
use crate::gec::{TRUSTED_CLIENT_TOKEN, sec_ms_gec};

pub const ID: &str = "edge-tts";
const DISPLAY_NAME: &str = "Edge TTS";
const DEFAULT_BASE_URL: &str =
    "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud";
/// Versión de Chromium que declara el cliente. Va dentro del token, así que debe coincidir con
/// el `User-Agent`. Se actualiza junto con `edge-tts` cuando el servicio la exige.
const CHROMIUM_FULL_VERSION: &str = "143.0.3650.75";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
                          (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36 Edg/143.0.0.0";
const ORIGIN: &str = "chrome-extension://jdiccldimpdaibmpdkjnbmckianbfold";
const OUTPUT_FORMAT: &str = "audio-24khz-48kbitrate-mono-mp3";
const MAX_CHUNK_BYTES: usize = 4096;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const RECEIVE_TIMEOUT: Duration = Duration::from_secs(60);
/// Reintentos si el servicio cierra la conexión sin mandar audio (suele ser pasajero).
const MAX_CLOSED_RETRIES: u32 = 2;

/// Voz para cuando no se indica idioma: la multilingüe lee cualquiera.
const DEFAULT_VOICE: &str = "en-US-EmmaMultilingualNeural";

/// Una voz neuronal por idioma, todas presentes en la lista de voces del servicio en diciembre
/// de 2026. `es` usa la mexicana, que es la que pide el proyecto.
const VOICES: [(Lang, &str); 20] = [
    (Lang::Arabic, "ar-SA-ZariyahNeural"),
    (Lang::ChineseSimplified, "zh-CN-XiaoxiaoNeural"),
    (Lang::ChineseTraditional, "zh-TW-HsiaoChenNeural"),
    (Lang::Dutch, "nl-NL-ColetteNeural"),
    (Lang::English, "en-US-AriaNeural"),
    (Lang::French, "fr-FR-YvetteNeural"),
    (Lang::German, "de-DE-TanjaNeural"),
    (Lang::Hindi, "hi-IN-SwaraNeural"),
    (Lang::Indonesian, "id-ID-GadisNeural"),
    (Lang::Italian, "it-IT-IsabellaNeural"),
    (Lang::Japanese, "ja-JP-NanamiNeural"),
    (Lang::Korean, "ko-KR-SunHiNeural"),
    (Lang::Polish, "pl-PL-ZofiaNeural"),
    (Lang::Portuguese, "pt-BR-FranciscaNeural"),
    (Lang::Russian, "ru-RU-SvetlanaNeural"),
    (Lang::Spanish, "es-MX-DaliaNeural"),
    (Lang::Thai, "th-TH-PremwadeeNeural"),
    (Lang::Turkish, "tr-TR-EmelNeural"),
    (Lang::Ukrainian, "uk-UA-PolinaNeural"),
    (Lang::Vietnamese, "vi-VN-HoaiMyNeural"),
];

pub const DESCRIPTOR: ProviderDescriptor<dyn TtsProvider> = ProviderDescriptor {
    id: ID,
    display_name: DISPLAY_NAME,
    settings_schema,
    build,
};

fn settings_schema() -> SettingsSchema {
    SettingsSchema {
        fields: vec![
            SettingsField {
                key: "voice",
                label: "Voice (for example es-MX-JorgeNeural)",
                kind: FieldKind::Text { default: None },
                required: false,
            },
            SettingsField {
                key: "base_url",
                label: "Base URL (for testing)",
                kind: FieldKind::Url { default: None },
                required: false,
            },
        ],
    }
}

fn build(values: &SettingsValues) -> Result<Arc<dyn TtsProvider>, ProviderError> {
    let mut provider = EdgeTts::new();
    if let Some(url) = values.text("base_url") {
        provider = provider.with_base_url(url)?;
    }
    if let Some(voice) = values.text("voice") {
        provider = provider.with_voice(voice)?;
    }
    Ok(Arc::new(provider))
}

fn table_voice(lang: Lang) -> Option<&'static str> {
    VOICES
        .iter()
        .find(|(candidate, _)| *candidate == lang)
        .map(|(_, voice)| *voice)
}

/// Idioma de una voz por su nombre: `es-MX-JorgeNeural` es español.
fn voice_lang(voice: &str) -> Option<Lang> {
    let mut parts = voice.splitn(3, '-');
    let language = parts.next()?;
    let region = parts.next()?;
    Lang::from_code(&format!("{language}-{region}"))
}

#[derive(Debug)]
pub struct EdgeTts {
    base_url: String,
    /// Voz elegida por el usuario. Solo rige para su propio idioma.
    voice: Option<String>,
    /// Segundos que el reloj local va atrasado respecto del servidor (negativo si adelantado).
    clock_skew: AtomicI64,
    retry_delay: Duration,
}

impl Default for EdgeTts {
    fn default() -> Self {
        Self::new()
    }
}

impl EdgeTts {
    pub fn new() -> Self {
        Self {
            base_url: DEFAULT_BASE_URL.to_owned(),
            voice: None,
            clock_skew: AtomicI64::new(0),
            retry_delay: Duration::from_secs(1),
        }
    }

    /// Para pruebas: apunta a un servidor WebSocket local (`ws://127.0.0.1:…`).
    pub fn with_base_url(mut self, base_url: &str) -> Result<Self, ProviderError> {
        let url = base_url.trim().trim_end_matches('/');
        let has_host = url
            .strip_prefix("wss://")
            .or_else(|| url.strip_prefix("ws://"))
            .is_some_and(|rest| !rest.is_empty() && !rest.starts_with('/'));
        if !has_host {
            return Err(ProviderError::Config(
                "la URL base debe empezar con ws:// o wss://".into(),
            ));
        }
        self.base_url = url.to_owned();
        Ok(self)
    }

    /// Fija la voz (`es-MX-JorgeNeural`). Se usa cuando se lee en el idioma de la voz; en los
    /// demás idiomas se usa la de la tabla.
    pub fn with_voice(mut self, voice: &str) -> Result<Self, ProviderError> {
        let voice = voice.trim();
        // Va dentro del SSML entre comillas: solo se aceptan los caracteres de los nombres reales.
        let valid = !voice.is_empty()
            && voice.len() <= 64
            && voice.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        if !valid {
            return Err(ProviderError::Config(
                "la voz solo puede tener letras, números y guiones (por ejemplo es-MX-JorgeNeural)"
                    .into(),
            ));
        }
        self.voice = Some(voice.to_owned());
        Ok(self)
    }

    #[cfg(test)]
    fn with_retry_delay(mut self, delay: Duration) -> Self {
        self.retry_delay = delay;
        self
    }

    fn voice_for(&self, lang: Option<Lang>) -> Result<String, ProviderError> {
        let Some(lang) = lang else {
            return Ok(self.voice.as_deref().unwrap_or(DEFAULT_VOICE).to_owned());
        };
        if let Some(voice) = self.voice.as_deref()
            && voice_lang(voice) == Some(lang)
        {
            return Ok(voice.to_owned());
        }
        table_voice(lang)
            .map(str::to_owned)
            .ok_or(ProviderError::UnsupportedLang(lang))
    }

    fn connection_url(&self) -> String {
        let now = unix_now() + self.clock_skew.load(Ordering::Relaxed);
        format!(
            "{}/edge/v1?TrustedClientToken={TRUSTED_CLIENT_TOKEN}&ConnectionId={}\
             &Sec-MS-GEC={}&Sec-MS-GEC-Version=2-{CHROMIUM_FULL_VERSION}",
            self.base_url,
            uuid::Uuid::new_v4().simple(),
            sec_ms_gec(now)
        )
    }

    /// Sintetiza un bloque de texto ya escapado, con los reintentos que el servicio necesita.
    async fn synthesize_chunk(&self, voice: &str, chunk: &str) -> Result<Vec<u8>, ProviderError> {
        let mut skew_corrected = false;
        let mut retries = 0;
        loop {
            match self.attempt(voice, chunk).await {
                Ok(audio) => return Ok(audio),
                Err(Attempt::Forbidden { server_time }) => {
                    let Some(server_time) = server_time.filter(|_| !skew_corrected) else {
                        return Err(ProviderError::Api {
                            status: 403,
                            message: "el servicio rechazó la conexión (¿reloj desfasado?)".into(),
                        });
                    };
                    self.clock_skew
                        .store(server_time - unix_now(), Ordering::Relaxed);
                    skew_corrected = true;
                }
                Err(Attempt::ClosedBeforeAudio(error)) => {
                    if retries >= MAX_CLOSED_RETRIES {
                        return Err(error);
                    }
                    tokio::time::sleep(self.retry_delay * 2u32.pow(retries)).await;
                    retries += 1;
                }
                Err(Attempt::Failed(error)) => return Err(error),
            }
        }
    }

    /// Una conexión: pide un bloque y junta el audio hasta `turn.end`.
    async fn attempt(&self, voice: &str, chunk: &str) -> Result<Vec<u8>, Attempt> {
        let mut request = self
            .connection_url()
            .into_client_request()
            .map_err(|error| Attempt::Failed(ProviderError::Config(error.to_string())))?;
        let headers = request.headers_mut();
        headers.insert("Pragma", HeaderValue::from_static("no-cache"));
        headers.insert("Cache-Control", HeaderValue::from_static("no-cache"));
        headers.insert("Origin", HeaderValue::from_static(ORIGIN));
        headers.insert("User-Agent", HeaderValue::from_static(USER_AGENT));
        headers.insert(
            "Accept-Language",
            HeaderValue::from_static("en-US,en;q=0.9"),
        );
        let muid = uuid::Uuid::new_v4().simple().to_string().to_uppercase();
        if let Ok(cookie) = HeaderValue::from_str(&format!("muid={muid};")) {
            headers.insert("Cookie", cookie);
        }

        let connecting = tokio::time::timeout(CONNECT_TIMEOUT, connect_async(request)).await;
        let (mut socket, _) = match connecting {
            Err(_) => {
                return Err(Attempt::Failed(ProviderError::Network(
                    "tiempo de espera agotado al conectar".into(),
                )));
            }
            Ok(Err(error)) => return Err(connect_error(error)),
            Ok(Ok(connected)) => connected,
        };

        let now = unix_now() + self.clock_skew.load(Ordering::Relaxed);
        let config = format!(
            "X-Timestamp:{}\r\nContent-Type:application/json; charset=utf-8\r\nPath:speech.config\
             \r\n\r\n{{\"context\":{{\"synthesis\":{{\"audio\":{{\"metadataoptions\":{{\
             \"sentenceBoundaryEnabled\":\"true\",\"wordBoundaryEnabled\":\"false\"}},\
             \"outputFormat\":\"{OUTPUT_FORMAT}\"}}}}}}}}\r\n",
            js_date(now)
        );
        let ssml = format!(
            "X-RequestId:{}\r\nContent-Type:application/ssml+xml\r\nX-Timestamp:{}Z\r\nPath:ssml\
             \r\n\r\n{}",
            uuid::Uuid::new_v4().simple(),
            js_date(now),
            ssml_document(voice, chunk)
        );
        for message in [config, ssml] {
            socket.send(Message::text(message)).await.map_err(|error| {
                Attempt::ClosedBeforeAudio(ProviderError::Network(error.to_string()))
            })?;
        }

        let mut audio = Vec::new();
        let mut turn_ended = false;
        let mut close_code = None;
        loop {
            let next = tokio::time::timeout(RECEIVE_TIMEOUT, socket.next())
                .await
                .map_err(|_| {
                    Attempt::Failed(ProviderError::Network(
                        "tiempo de espera agotado esperando audio".into(),
                    ))
                })?;
            let message = match next {
                None => break,
                Some(Err(WsError::ConnectionClosed | WsError::AlreadyClosed)) => break,
                Some(Err(error)) => {
                    // El servicio a veces corta la conexión con un reset (error 10054 en
                    // Windows) antes de mandar audio; es pasajero y se reintenta.
                    let error = ProviderError::Network(error.to_string());
                    return Err(if audio.is_empty() {
                        Attempt::ClosedBeforeAudio(error)
                    } else {
                        Attempt::Failed(error)
                    });
                }
                Some(Ok(message)) => message,
            };
            match message {
                Message::Text(text) => {
                    let path = text_path(&text).map_err(Attempt::Failed)?;
                    match path {
                        "turn.end" => {
                            turn_ended = true;
                            break;
                        }
                        "turn.start" | "response" | "audio.metadata" => {}
                        other => {
                            return Err(Attempt::Failed(ProviderError::InvalidResponse(format!(
                                "mensaje de texto con ruta desconocida «{}»",
                                shorten(other)
                            ))));
                        }
                    }
                }
                Message::Binary(frame) => {
                    if let Some(data) = audio_payload(&frame).map_err(Attempt::Failed)? {
                        audio.extend_from_slice(data);
                    }
                }
                Message::Close(frame) => {
                    close_code = frame.map(|frame| u16::from(frame.code));
                    break;
                }
                Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {}
            }
        }
        // Cierre amable; si el servicio ya cortó, no importa.
        let _ = socket.close(None).await;

        if turn_ended {
            if audio.is_empty() {
                return Err(Attempt::Failed(ProviderError::InvalidResponse(
                    "el servicio terminó sin enviar audio; la voz puede no poder leer este texto"
                        .into(),
                )));
            }
            return Ok(audio);
        }
        let code = close_code.map_or(String::new(), |code| format!(" (código {code})"));
        if audio.is_empty() {
            Err(Attempt::ClosedBeforeAudio(ProviderError::Network(format!(
                "el servicio cerró la conexión antes de enviar audio{code}"
            ))))
        } else {
            Err(Attempt::Failed(ProviderError::Network(format!(
                "el servicio cerró la conexión antes de terminar el audio{code}"
            ))))
        }
    }
}

/// Resultado de un intento fallido, para decidir si se reintenta.
enum Attempt {
    /// 403 al conectar: casi siempre el reloj local está desfasado. Lleva la hora del servidor.
    Forbidden {
        server_time: Option<i64>,
    },
    /// La conexión se cortó sin que llegara audio: se reintenta.
    ClosedBeforeAudio(ProviderError),
    Failed(ProviderError),
}

fn connect_error(error: WsError) -> Attempt {
    match error {
        WsError::Http(response) => {
            let status = response.status();
            match status.as_u16() {
                403 => Attempt::Forbidden {
                    server_time: response
                        .headers()
                        .get("date")
                        .and_then(|value| value.to_str().ok())
                        .and_then(parse_http_date),
                },
                429 => Attempt::Failed(ProviderError::RateLimited),
                code => Attempt::Failed(ProviderError::Api {
                    status: code,
                    message: status
                        .canonical_reason()
                        .unwrap_or("sin descripción")
                        .to_owned(),
                }),
            }
        }
        other => Attempt::Failed(ProviderError::Network(other.to_string())),
    }
}

fn shorten(text: &str) -> String {
    text.chars().take(40).collect()
}

/// Lee `Path` de un mensaje de texto: encabezados `Clave:valor` separados por CRLF y una línea
/// en blanco antes del cuerpo.
fn text_path(message: &str) -> Result<&str, ProviderError> {
    let (headers, _body) = message.split_once("\r\n\r\n").ok_or_else(|| {
        ProviderError::InvalidResponse("mensaje de texto sin separador de encabezados".into())
    })?;
    header_value(headers, "Path").ok_or_else(|| {
        ProviderError::InvalidResponse("mensaje de texto sin encabezado Path".into())
    })
}

fn header_value<'a>(headers: &'a str, name: &str) -> Option<&'a str> {
    headers.split("\r\n").find_map(|line| {
        let (key, value) = line.split_once(':')?;
        (key == name).then_some(value)
    })
}

/// Datos de audio de un mensaje binario: 2 bytes con el largo de los encabezados (big endian),
/// los encabezados y el audio. `None` es el mensaje vacío que cierra el flujo.
fn audio_payload(frame: &[u8]) -> Result<Option<&[u8]>, ProviderError> {
    let invalid = |message: &str| ProviderError::InvalidResponse(message.to_owned());
    let [high, low, rest @ ..] = frame else {
        return Err(invalid("mensaje binario sin largo de encabezados"));
    };
    let header_length = usize::from(u16::from_be_bytes([*high, *low]));
    if header_length > rest.len() {
        return Err(invalid("el largo de encabezados supera el mensaje binario"));
    }
    let (headers, data) = rest.split_at(header_length);
    let headers = std::str::from_utf8(headers)
        .map_err(|_| invalid("encabezados binarios que no son UTF-8"))?;
    if header_value(headers, "Path") != Some("audio") {
        return Err(invalid("mensaje binario que no es de audio"));
    }
    match (header_value(headers, "Content-Type"), data.is_empty()) {
        (Some("audio/mpeg"), false) => Ok(Some(data)),
        (None, true) => Ok(None),
        (Some("audio/mpeg"), true) => Err(invalid("mensaje de audio sin datos")),
        (Some(_), _) => Err(invalid("audio con un tipo de contenido inesperado")),
        (None, false) => Err(invalid("datos binarios sin tipo de contenido")),
    }
}

fn ssml_document(voice: &str, escaped_text: &str) -> String {
    format!(
        "<speak version='1.0' xmlns='http://www.w3.org/2001/10/synthesis' xml:lang='en-US'>\
         <voice name='{voice}'><prosody pitch='+0Hz' rate='+0%' volume='+0%'>{escaped_text}\
         </prosody></voice></speak>"
    )
}

/// El servicio rechaza algunos caracteres de control (el tabulador vertical de los PDF con OCR,
/// por ejemplo): se cambian por espacios. U+FFFE y U+FFFF tampoco existen en XML 1.0, así que
/// reciben el mismo trato. Después se escapa para XML.
fn escape_for_ssml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\u{0}'..='\u{8}'
            | '\u{b}'
            | '\u{c}'
            | '\u{e}'..='\u{1f}'
            | '\u{fffe}'
            | '\u{ffff}' => {
                out.push(' ');
            }
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            other => out.push(other),
        }
    }
    out
}

/// Caracteres que cierran una frase. Los de ancho completo (`。！？`) valen en cualquier lugar:
/// el japonés y el chino no llevan espacios. Los ASCII (`.!?`) solo cuentan si les sigue un
/// espacio, para no cortar "3.14" ni una URL.
const SENTENCE_END: [char; 6] = ['。', '！', '？', '.', '!', '?'];

/// Dónde cortar `window` (los primeros bytes de `rest`): después de la última frase completa, en
/// el último salto de línea o espacio, o en el borde de la ventana. Solo se aceptan cortes que
/// caigan en la segunda mitad de la ventana: un salto temprano (`"a\n"` y 8 KB de texto) daría
/// un bloque minúsculo y una conexión de más. Devuelve el índice donde termina el bloque.
fn split_point(rest: &str, window: &str) -> usize {
    let half = window.len() / 2;
    if let Some(newline) = window.rfind('\n').filter(|&index| index >= half) {
        return newline;
    }
    if let Some(end) = last_sentence_end(rest, window).filter(|&index| index >= half) {
        return end;
    }
    window
        .rfind(char::is_whitespace)
        .filter(|&index| index >= half)
        .unwrap_or(window.len())
}

/// Índice justo después del último carácter que cierra una frase dentro de `window`.
fn last_sentence_end(rest: &str, window: &str) -> Option<usize> {
    let half = window.len() / 2;
    for (index, c) in window.char_indices().rev() {
        if index + c.len_utf8() <= half {
            return None;
        }
        if !SENTENCE_END.contains(&c) {
            continue;
        }
        let end = index + c.len_utf8();
        if !c.is_ascii() || rest[end..].chars().next().is_none_or(char::is_whitespace) {
            return Some(end);
        }
    }
    None
}

/// Divide el texto (ya escapado) en bloques de hasta `max` bytes. Prefiere cortar en un salto de
/// línea, después en el fin de una frase y después en un espacio (ver `split_point`); sin ellos,
/// en un límite de carácter UTF-8. Nunca parte una entidad como `&amp;`. El texto no se pierde ni
/// se duplica: solo se descartan los espacios de los bordes de cada bloque.
fn split_text(text: &str, max: usize) -> Result<Vec<String>, ProviderError> {
    let mut chunks = Vec::new();
    let mut rest = text;
    while rest.len() > max {
        let mut end = max;
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        let window = &rest[..end];
        let mut split_at = split_point(rest, window);
        while let Some(ampersand) = window[..split_at].rfind('&') {
            if window[ampersand..split_at].contains(';') {
                break;
            }
            split_at = ampersand;
        }
        let first_is_space = rest.chars().next().is_some_and(char::is_whitespace);
        if split_at == 0 && !first_is_space {
            return Err(ProviderError::Config(
                "el texto no se puede dividir en bloques para leerlo".into(),
            ));
        }
        let chunk = window[..split_at].trim();
        if !chunk.is_empty() {
            chunks.push(chunk.to_owned());
        }
        // Si no se avanzó nada, el bloque empieza con un espacio: se descarta ese carácter.
        let advance = if split_at == 0 {
            rest.chars().next().map_or(1, char::len_utf8)
        } else {
            split_at
        };
        rest = &rest[advance..];
    }
    let remaining = rest.trim();
    if !remaining.is_empty() {
        chunks.push(remaining.to_owned());
    }
    Ok(chunks)
}

#[async_trait::async_trait]
impl TtsProvider for EdgeTts {
    fn id(&self) -> &'static str {
        ID
    }

    fn display_name(&self) -> &str {
        DISPLAY_NAME
    }

    fn supports(&self, lang: Lang) -> bool {
        table_voice(lang).is_some()
    }

    async fn synthesize(&self, text: &str, lang: Option<Lang>) -> Result<Audio, ProviderError> {
        let voice = self.voice_for(lang)?;
        let chunks = split_text(&escape_for_ssml(text), MAX_CHUNK_BYTES)?;
        if chunks.is_empty() {
            return Err(ProviderError::Config("no hay texto para leer".into()));
        }
        let mut bytes = Vec::new();
        for chunk in &chunks {
            bytes.extend(self.synthesize_chunk(&voice, chunk).await?);
        }
        Ok(Audio {
            bytes,
            content_type: "audio/mpeg".into(),
        })
    }
}

#[cfg(test)]
mod tests;
