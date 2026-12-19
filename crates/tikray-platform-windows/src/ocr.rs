//! OCR de Windows (`Windows.Media.Ocr`).
//!
//! Reconoce los idiomas del perfil del usuario que tengan instalado el paquete de OCR. Bloquea hasta
//! terminar: llamarlo fuera del hilo de la UI.

use std::fmt;

use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Security::Cryptography::CryptographicBuffer;

use crate::capture::Capture;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcrText {
    /// Una línea por renglón reconocido.
    pub text: String,
    /// Idioma usado, como etiqueta BCP-47 (por ejemplo, `es-MX`).
    pub language: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OcrError {
    /// Ningún idioma del perfil tiene el paquete de OCR instalado.
    NoLanguage,
    /// La región supera el tamaño que acepta el OCR de Windows.
    TooLarge {
        max: u32,
    },
    Windows(String),
}

impl fmt::Display for OcrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoLanguage => write!(
                f,
                "no hay idiomas con OCR instalados; agrega uno en Configuración > Hora e idioma > Idioma"
            ),
            Self::TooLarge { max } => write!(f, "la región supera {max} píxeles por lado"),
            Self::Windows(message) => write!(f, "error del OCR de Windows: {message}"),
        }
    }
}

impl std::error::Error for OcrError {}

impl From<windows::core::Error> for OcrError {
    fn from(error: windows::core::Error) -> Self {
        Self::Windows(error.message())
    }
}

pub fn recognize(image: &Capture) -> Result<OcrText, OcrError> {
    // Devuelve un objeto nulo (que windows-rs entrega como error) si no hay idioma disponible.
    let engine =
        OcrEngine::TryCreateFromUserProfileLanguages().map_err(|_| OcrError::NoLanguage)?;
    let max = OcrEngine::MaxImageDimension()?;
    if image.width > max || image.height > max {
        return Err(OcrError::TooLarge { max });
    }
    // El texto de interfaz (11-12 pt) es chico para el OCR de Windows: al doble confunde menos
    // letras ("año" y no "ano", "el" y no "eI"). Solo si sigue dentro del límite.
    let upscaled;
    let image = if image.width * 2 <= max && image.height * 2 <= max {
        upscaled = upscale_2x(image);
        &upscaled
    } else {
        image
    };

    let buffer = CryptographicBuffer::CreateFromByteArray(&image.bgra)?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
        &buffer,
        BitmapPixelFormat::Bgra8,
        image.width as i32,
        image.height as i32,
    )?;
    let result = engine.RecognizeAsync(&bitmap)?.join()?;

    let mut lines = Vec::new();
    for line in result.Lines()? {
        lines.push(String::from_utf16_lossy(&line.Text()?));
    }
    Ok(OcrText {
        text: lines.join("\n"),
        language: String::from_utf16_lossy(&engine.RecognizerLanguage()?.LanguageTag()?),
    })
}

/// Amplía al doble con interpolación bilineal: cada píxel nuevo promedia sus vecinos originales,
/// así los bordes de las letras quedan suaves en vez de escalonados.
fn upscale_2x(image: &Capture) -> Capture {
    let (width, height) = (image.width as usize, image.height as usize);
    let (new_width, new_height) = (width * 2, height * 2);
    let mut bgra = vec![0u8; new_width * new_height * 4];
    let source =
        |x: usize, y: usize, channel: usize| f32::from(image.bgra[(y * width + x) * 4 + channel]);
    for y in 0..new_height {
        // Centro del píxel nuevo en coordenadas de la imagen original.
        let sy = ((y as f32 + 0.5) / 2.0 - 0.5).clamp(0.0, (height - 1) as f32);
        let (y0, fy) = (sy.floor() as usize, sy.fract());
        let y1 = (y0 + 1).min(height - 1);
        for x in 0..new_width {
            let sx = ((x as f32 + 0.5) / 2.0 - 0.5).clamp(0.0, (width - 1) as f32);
            let (x0, fx) = (sx.floor() as usize, sx.fract());
            let x1 = (x0 + 1).min(width - 1);
            for channel in 0..4 {
                let top = source(x0, y0, channel) * (1.0 - fx) + source(x1, y0, channel) * fx;
                let bottom = source(x0, y1, channel) * (1.0 - fx) + source(x1, y1, channel) * fx;
                bgra[(y * new_width + x) * 4 + channel] =
                    (top * (1.0 - fy) + bottom * fy).round() as u8;
            }
        }
    }
    Capture {
        width: new_width as u32,
        height: new_height as u32,
        bgra,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upscale_doubles_size_and_keeps_flat_colors() {
        let image = Capture {
            width: 2,
            height: 1,
            bgra: vec![10, 20, 30, 255, 10, 20, 30, 255],
        };
        let big = upscale_2x(&image);
        assert_eq!((big.width, big.height), (4, 2));
        assert!(
            big.bgra
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| *p == [10, 20, 30, 255])
        );
    }
}
