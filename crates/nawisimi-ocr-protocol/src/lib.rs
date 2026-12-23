//! Mensajes entre nawisimi y el proceso del motor PaddleOCR (`nawisimi-ocr.exe`), y las constantes que
//! los dos lados comparten. Decisión 0011.
//!
//! Va por la entrada y la salida estándar del proceso, en binario. Cada mensaje es:
//!
//! ```text
//! [tipo: u8][largo: u32 LE][contenido: largo bytes]
//! ```
//!
//! | Tipo | Dirección | Mensaje | Contenido |
//! | --- | --- | --- | --- |
//! | `0x01` | nawisimi → motor | `Recognize` | `ancho: u32`, `alto: u32`, `ancho * alto * 4` bytes BGRA |
//! | `0x80` | motor → nawisimi | `Hello` | `protocolo: u16`, versión del motor en UTF-8 (el resto) |
//! | `0x81` | motor → nawisimi | `Lines` | `cantidad: u32` y por línea `x, y, ancho, alto, largo del texto: u32` + texto UTF-8 |
//! | `0x82` | motor → nawisimi | `Error` | `código: u8`, mensaje en UTF-8 (el resto) |
//!
//! Todos los enteros son little-endian. Las cajas de `Lines` están en píxeles de la imagen que se
//! envió, no de la ampliada que usa el motor por dentro. La imagen BGRA va sin codificar (un base64
//! sumaría un tercio y una copia): una captura típica pesa unos MB y la entrada estándar la mueve
//! en pocos milisegundos.
//!
//! Orden de una sesión: el motor responde `Hello` (o `Error`, y termina) apenas arranca; después
//! contesta cada `Recognize` con un `Lines` o un `Error`. Que nawisimi cierre la entrada estándar es
//! la orden de terminar.
//!
//! Sin dependencias a propósito: el motor se compila aparte, con otra CRT, y no debe arrastrar
//! `nawisimi-core` ni `tokio`.

use std::fmt;
use std::io::{self, ErrorKind, Read, Write};
use std::time::Duration;

/// Versión del formato de los mensajes. Súbela con cualquier cambio incompatible: el motor la
/// envía en `Hello` y nawisimi descarta un motor de otra versión.
pub const PROTOCOL_VERSION: u16 = 1;

/// Tiempo que el motor espera un pedido nuevo antes de terminar solo. Con el proceso termina la
/// memoria que ONNX Runtime no devuelve al sistema; mientras tanto, una segunda captura seguida
/// no paga la carga de los modelos.
pub const ENGINE_IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// Nombre del ejecutable del motor, junto a `nawisimi.exe`.
pub const ENGINE_EXE_NAME: &str = "nawisimi-ocr.exe";
/// Carpeta de los modelos, junto a `nawisimi.exe`.
pub const MODELS_DIR_NAME: &str = "models";
/// Modelo de detección de texto (PP-OCRv5 mobile).
pub const DETECTION_MODEL: &str = "pp-ocrv5_mobile_det.onnx";
/// Modelo de reconocimiento de alfabeto latino (PP-OCRv5 mobile).
pub const RECOGNITION_MODEL: &str = "latin_pp-ocrv5_mobile_rec.onnx";
/// Diccionario de caracteres del modelo de reconocimiento.
pub const DICTIONARY: &str = "ppocrv5_latin_dict.txt";
/// Los archivos que el motor necesita dentro de `models\`.
pub const MODEL_FILES: [&str; 3] = [DETECTION_MODEL, RECOGNITION_MODEL, DICTIONARY];

/// Lado máximo de una imagen, en píxeles. Pasarlo es `ImageTooLarge`.
pub const MAX_SIDE: u32 = 8192;
/// Píxeles máximos de una imagen (128 MB en BGRA). Pone un tope a lo que un mensaje puede pedir
/// reservar.
pub const MAX_PIXELS: u64 = 32_000_000;

/// Largo máximo del contenido de una respuesta: el texto de una pantalla entera cabe de sobra.
const MAX_RESPONSE_LEN: u32 = 16 * 1024 * 1024;

const TAG_RECOGNIZE: u8 = 0x01;
const TAG_HELLO: u8 = 0x80;
const TAG_LINES: u8 = 0x81;
const TAG_ERROR: u8 = 0x82;

/// Un pedido de nawisimi al motor.
#[derive(Clone, PartialEq, Eq)]
pub enum Request {
    /// Reconocer el texto de una imagen BGRA de `width * height * 4` bytes.
    Recognize {
        width: u32,
        height: u32,
        bgra: Vec<u8>,
    },
}

/// Sin los píxeles: son una captura de la pantalla del usuario y no deben llegar a los logs.
impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Recognize { width, height, .. } => write!(f, "Recognize({width}x{height})"),
        }
    }
}

/// Una línea de texto con su caja, en píxeles de la imagen enviada.
#[derive(Clone, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Sin el texto: lo reconocido puede ser privado y no debe llegar a los logs.
impl fmt::Debug for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Line({} caracteres)", self.text.chars().count())
    }
}

/// Por qué falló el motor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    /// El procesador no tiene AVX2, que ONNX Runtime necesita.
    NoAvx2,
    /// Falta un archivo de `models\`; el mensaje dice cuál.
    ModelMissing,
    /// Falló ONNX Runtime o el procesamiento de la imagen.
    Runtime,
    /// El pedido no es válido (tamaño de imagen, por ejemplo).
    BadRequest,
}

impl ErrorCode {
    const fn to_byte(self) -> u8 {
        match self {
            Self::NoAvx2 => 1,
            Self::ModelMissing => 2,
            Self::Runtime => 3,
            Self::BadRequest => 4,
        }
    }

    fn from_byte(byte: u8) -> Option<Self> {
        Some(match byte {
            1 => Self::NoAvx2,
            2 => Self::ModelMissing,
            3 => Self::Runtime,
            4 => Self::BadRequest,
            _ => return None,
        })
    }
}

/// Error tipado del motor. El mensaje es un detalle técnico en inglés o español, no para traducir.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineError {
    pub code: ErrorCode,
    pub message: String,
}

impl EngineError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// Lo que el motor responde.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Response {
    /// El motor arrancó bien: su versión del protocolo y la de su ejecutable.
    Hello {
        protocol: u16,
        engine_version: String,
    },
    /// El texto reconocido, en el orden de lectura.
    Lines(Vec<Line>),
    Error(EngineError),
}

/// Un mensaje que no se pudo leer o escribir.
#[derive(Debug)]
pub enum ProtocolError {
    /// Falló la entrada o la salida, o el otro lado cerró a mitad de un mensaje.
    Io(io::Error),
    /// Un tipo de mensaje que este lado no conoce.
    UnknownTag(u8),
    /// El largo declarado pasa lo que el mensaje admite.
    TooLarge { len: u64 },
    /// El contenido no sigue el formato.
    Malformed(&'static str),
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "error de entrada o salida: {error}"),
            Self::UnknownTag(tag) => write!(f, "mensaje de tipo desconocido ({tag:#04x})"),
            Self::TooLarge { len } => write!(f, "mensaje demasiado grande ({len} bytes)"),
            Self::Malformed(why) => write!(f, "mensaje mal formado: {why}"),
        }
    }
}

impl std::error::Error for ProtocolError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for ProtocolError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// ¿Cabe una imagen de `width` x `height`? Sin ceros, dentro de `MAX_SIDE` y de `MAX_PIXELS`.
pub fn image_size_is_valid(width: u32, height: u32) -> bool {
    width > 0
        && height > 0
        && width <= MAX_SIDE
        && height <= MAX_SIDE
        && u64::from(width) * u64::from(height) <= MAX_PIXELS
}

// --- Escritura ---------------------------------------------------------------------------------

fn write_frame(writer: &mut impl Write, tag: u8, parts: &[&[u8]]) -> Result<(), ProtocolError> {
    let len: usize = parts.iter().map(|part| part.len()).sum();
    let len = u32::try_from(len).map_err(|_| ProtocolError::TooLarge { len: len as u64 })?;
    writer.write_all(&[tag])?;
    writer.write_all(&len.to_le_bytes())?;
    for part in parts {
        writer.write_all(part)?;
    }
    writer.flush()?;
    Ok(())
}

/// Envía un pedido de reconocimiento. Recibe los píxeles prestados para no copiarlos. Falla con
/// `Malformed` si el tamaño no es válido o no coincide con los bytes.
pub fn write_recognize(
    writer: &mut impl Write,
    width: u32,
    height: u32,
    bgra: &[u8],
) -> Result<(), ProtocolError> {
    if !image_size_is_valid(width, height) {
        return Err(ProtocolError::Malformed("tamaño de imagen no válido"));
    }
    if bgra.len() as u64 != u64::from(width) * u64::from(height) * 4 {
        return Err(ProtocolError::Malformed(
            "los bytes no coinciden con el tamaño",
        ));
    }
    write_frame(
        writer,
        TAG_RECOGNIZE,
        &[&width.to_le_bytes(), &height.to_le_bytes(), bgra],
    )
}

/// Envía una respuesta del motor.
pub fn write_response(writer: &mut impl Write, response: &Response) -> Result<(), ProtocolError> {
    match response {
        Response::Hello {
            protocol,
            engine_version,
        } => write_frame(
            writer,
            TAG_HELLO,
            &[&protocol.to_le_bytes(), engine_version.as_bytes()],
        ),
        Response::Lines(lines) => {
            let mut payload = Vec::new();
            let count = u32::try_from(lines.len()).map_err(|_| ProtocolError::TooLarge {
                len: lines.len() as u64,
            })?;
            payload.extend_from_slice(&count.to_le_bytes());
            for line in lines {
                for value in [line.x, line.y, line.width, line.height] {
                    payload.extend_from_slice(&value.to_le_bytes());
                }
                let text_len =
                    u32::try_from(line.text.len()).map_err(|_| ProtocolError::TooLarge {
                        len: line.text.len() as u64,
                    })?;
                payload.extend_from_slice(&text_len.to_le_bytes());
                payload.extend_from_slice(line.text.as_bytes());
            }
            write_frame(writer, TAG_LINES, &[&payload])
        }
        Response::Error(error) => write_frame(
            writer,
            TAG_ERROR,
            &[&[error.code.to_byte()], error.message.as_bytes()],
        ),
    }
}

// --- Lectura -----------------------------------------------------------------------------------

/// Lee el tipo del siguiente mensaje: `None` si el otro lado cerró justo entre dos mensajes.
fn read_tag(reader: &mut impl Read) -> Result<Option<u8>, ProtocolError> {
    let mut tag = [0u8; 1];
    loop {
        match reader.read(&mut tag) {
            Ok(0) => return Ok(None),
            Ok(_) => return Ok(Some(tag[0])),
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(error.into()),
        }
    }
}

fn read_u32(reader: &mut impl Read) -> Result<u32, ProtocolError> {
    let mut bytes = [0u8; 4];
    reader.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

/// Lee un pedido: `None` si nawisimi cerró la entrada (la orden de terminar). El largo y el tamaño
/// de la imagen se validan antes de reservar memoria, así que un mensaje basura no pide gigas.
pub fn read_request(reader: &mut impl Read) -> Result<Option<Request>, ProtocolError> {
    let Some(tag) = read_tag(reader)? else {
        return Ok(None);
    };
    if tag != TAG_RECOGNIZE {
        return Err(ProtocolError::UnknownTag(tag));
    }
    let len = read_u32(reader)?;
    let width = read_u32(reader)?;
    let height = read_u32(reader)?;
    if !image_size_is_valid(width, height) {
        return Err(ProtocolError::Malformed("tamaño de imagen no válido"));
    }
    let pixels = u64::from(width) * u64::from(height) * 4;
    if u64::from(len) != pixels + 8 {
        return Err(ProtocolError::Malformed(
            "el largo no coincide con el tamaño de la imagen",
        ));
    }
    let mut bgra = vec![0u8; pixels as usize];
    reader.read_exact(&mut bgra)?;
    Ok(Some(Request::Recognize {
        width,
        height,
        bgra,
    }))
}

/// Lee una respuesta: `None` si el motor cerró la salida entre dos mensajes (terminó).
pub fn read_response(reader: &mut impl Read) -> Result<Option<Response>, ProtocolError> {
    let Some(tag) = read_tag(reader)? else {
        return Ok(None);
    };
    if !matches!(tag, TAG_HELLO | TAG_LINES | TAG_ERROR) {
        return Err(ProtocolError::UnknownTag(tag));
    }
    let len = read_u32(reader)?;
    if len > MAX_RESPONSE_LEN {
        return Err(ProtocolError::TooLarge {
            len: u64::from(len),
        });
    }
    let mut payload = vec![0u8; len as usize];
    reader.read_exact(&mut payload)?;
    let mut cursor = Cursor::new(&payload);
    let response = match tag {
        TAG_HELLO => Response::Hello {
            protocol: cursor.u16()?,
            engine_version: cursor.rest_as_text()?,
        },
        TAG_LINES => {
            let count = cursor.u32()?;
            // El contador viene de afuera: no se reserva por él. Cada línea ocupa al menos 20 bytes.
            let mut lines = Vec::with_capacity((count as usize).min(payload.len() / 20));
            for _ in 0..count {
                let (x, y, width, height) =
                    (cursor.u32()?, cursor.u32()?, cursor.u32()?, cursor.u32()?);
                let text_len = cursor.u32()? as usize;
                let text = String::from_utf8(cursor.take(text_len)?.to_vec())
                    .map_err(|_| ProtocolError::Malformed("texto que no es UTF-8"))?;
                lines.push(Line {
                    text,
                    x,
                    y,
                    width,
                    height,
                });
            }
            cursor.finish()?;
            Response::Lines(lines)
        }
        _ => {
            let code = ErrorCode::from_byte(cursor.u8()?)
                .ok_or(ProtocolError::Malformed("código de error desconocido"))?;
            Response::Error(EngineError {
                code,
                message: cursor.rest_as_text()?,
            })
        }
    };
    Ok(Some(response))
}

/// Lector de un contenido ya leído: cada lectura falla en vez de pasarse del final.
struct Cursor<'a> {
    rest: &'a [u8],
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { rest: bytes }
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8], ProtocolError> {
        if len > self.rest.len() {
            return Err(ProtocolError::Malformed(
                "el contenido termina antes de lo previsto",
            ));
        }
        let (head, tail) = self.rest.split_at(len);
        self.rest = tail;
        Ok(head)
    }

    fn u8(&mut self) -> Result<u8, ProtocolError> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, ProtocolError> {
        let bytes = self.take(2)?;
        Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    fn u32(&mut self) -> Result<u32, ProtocolError> {
        let bytes = self.take(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn rest_as_text(&mut self) -> Result<String, ProtocolError> {
        let bytes = std::mem::take(&mut self.rest);
        String::from_utf8(bytes.to_vec())
            .map_err(|_| ProtocolError::Malformed("texto que no es UTF-8"))
    }

    /// El contenido debe haberse leído entero.
    fn finish(&self) -> Result<(), ProtocolError> {
        if self.rest.is_empty() {
            Ok(())
        } else {
            Err(ProtocolError::Malformed(
                "sobran bytes al final del contenido",
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn bytes_of(response: &Response) -> Vec<u8> {
        let mut out = Vec::new();
        write_response(&mut out, response).unwrap();
        out
    }

    fn line(text: &str, x: u32) -> Line {
        Line {
            text: text.into(),
            x,
            y: 4,
            width: 100,
            height: 12,
        }
    }

    #[test]
    fn a_recognize_request_round_trips_with_its_pixels() {
        let bgra: Vec<u8> = (0..3 * 2 * 4).map(|n| n as u8).collect();
        let mut wire = Vec::new();
        write_recognize(&mut wire, 3, 2, &bgra).unwrap();
        // Tipo, largo (8 + 24) y el contenido.
        assert_eq!(wire[0], 0x01);
        assert_eq!(&wire[1..5], &32u32.to_le_bytes());
        assert_eq!(wire.len(), 5 + 32);

        let request = read_request(&mut wire.as_slice()).unwrap().unwrap();
        assert_eq!(
            request,
            Request::Recognize {
                width: 3,
                height: 2,
                bgra
            }
        );
    }

    #[test]
    fn requests_end_cleanly_when_the_input_closes_between_messages() {
        assert!(read_request(&mut [].as_slice()).unwrap().is_none());
        // Dos pedidos seguidos y luego el cierre.
        let mut wire = Vec::new();
        write_recognize(&mut wire, 1, 1, &[1, 2, 3, 4]).unwrap();
        write_recognize(&mut wire, 1, 2, &[0; 8]).unwrap();
        let mut reader = wire.as_slice();
        assert!(read_request(&mut reader).unwrap().is_some());
        assert!(read_request(&mut reader).unwrap().is_some());
        assert!(read_request(&mut reader).unwrap().is_none());
    }

    #[test]
    fn a_request_cut_in_the_middle_is_an_error_not_a_clean_end() {
        let mut wire = Vec::new();
        write_recognize(&mut wire, 2, 2, &[7; 16]).unwrap();
        for cut in [1, 3, 5, 9, wire.len() - 1] {
            let result = read_request(&mut &wire[..cut]);
            assert!(
                matches!(&result, Err(ProtocolError::Io(error)) if error.kind() == ErrorKind::UnexpectedEof),
                "corte en {cut}: {result:?}"
            );
        }
    }

    #[test]
    fn invalid_requests_are_rejected_before_reserving_memory() {
        let frame = |tag: u8, len: u32, width: u32, height: u32| {
            let mut wire = vec![tag];
            wire.extend_from_slice(&len.to_le_bytes());
            wire.extend_from_slice(&width.to_le_bytes());
            wire.extend_from_slice(&height.to_le_bytes());
            wire
        };
        // Tipo desconocido.
        assert!(matches!(
            read_request(&mut frame(0x7f, 8, 1, 1).as_slice()),
            Err(ProtocolError::UnknownTag(0x7f))
        ));
        // Imagen vacía, con un lado enorme o con demasiados píxeles: no hay bytes detrás y aun así
        // se rechaza sin intentar reservarlos.
        for (width, height) in [
            (0, 5),
            (5, 0),
            (MAX_SIDE + 1, 1),
            (8000, 8000),
            (u32::MAX, u32::MAX),
        ] {
            let wire = frame(0x01, 8 + 4, width, height);
            assert!(
                matches!(
                    read_request(&mut wire.as_slice()),
                    Err(ProtocolError::Malformed(_))
                ),
                "{width}x{height}"
            );
        }
        // El largo declarado no coincide con la imagen.
        assert!(matches!(
            read_request(&mut frame(0x01, 99, 2, 2).as_slice()),
            Err(ProtocolError::Malformed(_))
        ));
    }

    #[test]
    fn writing_checks_the_size_and_the_byte_count() {
        let mut out = Vec::new();
        assert!(write_recognize(&mut out, 0, 1, &[]).is_err());
        assert!(write_recognize(&mut out, 2, 2, &[0; 15]).is_err());
        assert!(write_recognize(&mut out, MAX_SIDE + 1, 1, &[]).is_err());
        assert!(out.is_empty(), "un pedido inválido no deja bytes a medias");
    }

    #[test]
    fn every_response_round_trips() {
        let responses = [
            Response::Hello {
                protocol: PROTOCOL_VERSION,
                engine_version: "0.1.0".into(),
            },
            Response::Lines(vec![]),
            Response::Lines(vec![line("Hola mundo", 3), line("¿Qué tal? 日本語 ñ", 40)]),
            Response::Error(EngineError::new(ErrorCode::NoAvx2, "sin AVX2")),
            Response::Error(EngineError::new(ErrorCode::ModelMissing, "models\\x.onnx")),
            Response::Error(EngineError::new(ErrorCode::Runtime, "")),
            Response::Error(EngineError::new(ErrorCode::BadRequest, "tamaño")),
        ];
        for response in responses {
            let wire = bytes_of(&response);
            let read = read_response(&mut wire.as_slice()).unwrap().unwrap();
            assert_eq!(read, response);
        }
    }

    #[test]
    fn responses_follow_the_documented_layout() {
        let wire = bytes_of(&Response::Hello {
            protocol: 1,
            engine_version: "x".into(),
        });
        assert_eq!(wire, [0x80, 3, 0, 0, 0, 1, 0, b'x']);

        let wire = bytes_of(&Response::Lines(vec![Line {
            text: "ab".into(),
            x: 1,
            y: 2,
            width: 3,
            height: 4,
        }]));
        let mut expected = vec![0x81];
        expected.extend_from_slice(&(4u32 + 20 + 2).to_le_bytes());
        expected.extend_from_slice(&1u32.to_le_bytes());
        for value in [1u32, 2, 3, 4, 2] {
            expected.extend_from_slice(&value.to_le_bytes());
        }
        expected.extend_from_slice(b"ab");
        assert_eq!(wire, expected);

        assert_eq!(
            bytes_of(&Response::Error(EngineError::new(ErrorCode::Runtime, "e"))),
            [0x82, 2, 0, 0, 0, 3, b'e']
        );
    }

    #[test]
    fn responses_end_cleanly_and_report_a_cut() {
        assert!(read_response(&mut [].as_slice()).unwrap().is_none());
        let wire = bytes_of(&Response::Lines(vec![line("texto", 0)]));
        for cut in 1..wire.len() {
            assert!(read_response(&mut &wire[..cut]).is_err(), "corte en {cut}");
        }
    }

    #[test]
    fn malformed_responses_are_errors_and_never_panic() {
        let frame = |tag: u8, payload: &[u8]| {
            let mut wire = vec![tag];
            wire.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            wire.extend_from_slice(payload);
            wire
        };
        // Tipo desconocido.
        assert!(matches!(
            read_response(&mut frame(0x10, &[]).as_slice()),
            Err(ProtocolError::UnknownTag(0x10))
        ));
        // Hello sin versión; código de error desconocido o ausente.
        assert!(read_response(&mut frame(0x80, &[1]).as_slice()).is_err());
        assert!(read_response(&mut frame(0x82, &[99, b'x']).as_slice()).is_err());
        assert!(read_response(&mut frame(0x82, &[]).as_slice()).is_err());
        // Texto que no es UTF-8.
        assert!(read_response(&mut frame(0x82, &[3, 0xff, 0xfe]).as_slice()).is_err());
        // Un contador de líneas que miente no hace reservar memoria ni leer de más.
        assert!(read_response(&mut frame(0x81, &u32::MAX.to_le_bytes()).as_slice()).is_err());
        // Un texto que dice medir más de lo que queda.
        let mut payload = 1u32.to_le_bytes().to_vec();
        for value in [0u32, 0, 1, 1, 50] {
            payload.extend_from_slice(&value.to_le_bytes());
        }
        payload.extend_from_slice(b"corto");
        assert!(read_response(&mut frame(0x81, &payload).as_slice()).is_err());
        // Bytes de sobra después de la última línea.
        let mut wire = bytes_of(&Response::Lines(vec![line("a", 0)]));
        wire.extend_from_slice(&[0]);
        wire[1] += 1; // el largo declarado incluye el byte de sobra
        assert!(read_response(&mut wire.as_slice()).is_err());
    }

    #[test]
    fn an_oversized_response_is_refused_without_reading_it() {
        let mut wire = vec![0x81];
        wire.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(matches!(
            read_response(&mut wire.as_slice()),
            Err(ProtocolError::TooLarge { .. })
        ));
    }

    #[test]
    fn debug_never_shows_pixels_or_text() {
        let request = Request::Recognize {
            width: 1,
            height: 1,
            bgra: vec![9, 9, 9, 9],
        };
        assert_eq!(format!("{request:?}"), "Recognize(1x1)");
        assert!(!format!("{:?}", line("secreto", 0)).contains("secreto"));
    }

    #[test]
    fn the_model_list_matches_the_names() {
        assert_eq!(
            MODEL_FILES,
            [DETECTION_MODEL, RECOGNITION_MODEL, DICTIONARY]
        );
        assert!(MODEL_FILES.iter().all(|name| !name.contains(['/', '\\'])));
    }

    #[test]
    fn size_limits() {
        assert!(image_size_is_valid(1, 1));
        assert!(image_size_is_valid(MAX_SIDE, 1000));
        assert!(!image_size_is_valid(0, 1));
        assert!(!image_size_is_valid(MAX_SIDE + 1, 1));
        assert!(!image_size_is_valid(MAX_SIDE, MAX_SIDE));
    }
}
