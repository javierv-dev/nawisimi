use crate::{Lang, ProviderError};

/// Imagen a reconocer, en píxeles BGRA de 8 bits (el formato de la captura de Windows).
/// Los campos son privados para que el tamaño del búfer siempre coincida con las medidas.
#[derive(Clone, PartialEq, Eq)]
pub struct OcrImage {
    width: u32,
    height: u32,
    bgra: Vec<u8>,
}

impl OcrImage {
    /// `bgra` debe tener `width * height * 4` bytes, fila por fila.
    pub fn new(width: u32, height: u32, bgra: Vec<u8>) -> Result<Self, ProviderError> {
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4));
        if width == 0 || height == 0 || expected != Some(bgra.len()) {
            return Err(ProviderError::InvalidResponse(format!(
                "imagen de {width}x{height} con {} bytes",
                bgra.len()
            )));
        }
        Ok(Self {
            width,
            height,
            bgra,
        })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn bgra(&self) -> &[u8] {
        &self.bgra
    }
}

impl std::fmt::Debug for OcrImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "OcrImage({}x{})", self.width, self.height)
    }
}

/// Rectángulo en píxeles de la imagen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bounds {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, PartialEq, Eq)]
pub struct OcrLine {
    pub text: String,
    /// `None` si el proveedor no informa posiciones (ver `OcrProvider::returns_boxes`).
    pub bounds: Option<Bounds>,
}

/// Sin el texto: lo reconocido puede ser privado y no debe llegar a los logs.
impl std::fmt::Debug for OcrLine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "OcrLine({} caracteres)", self.text.chars().count())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcrResult {
    pub lines: Vec<OcrLine>,
    /// Idioma con el que se reconoció, si el proveedor lo informa.
    pub lang: Option<Lang>,
}

impl OcrResult {
    /// El texto completo, una línea por renglón.
    pub fn text(&self) -> String {
        self.lines
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[async_trait::async_trait]
pub trait OcrProvider: Send + Sync {
    fn id(&self) -> &'static str;
    fn display_name(&self) -> &str;

    /// Si informa la posición de cada línea: lo necesita la traducción de imágenes (versión 2.0).
    fn returns_boxes(&self) -> bool;

    /// Idiomas que puede reconocer ahora; con el OCR de Windows, los que tienen el paquete
    /// instalado. La interfaz los ofrece y avisa qué instalar si falta uno.
    fn available_langs(&self) -> Vec<Lang>;

    /// Reconoce en `lang`, o en el idioma por defecto del proveedor si es `None`. Falla con
    /// `ProviderError::NotInstalled` si ese idioma no está disponible. Como en la traducción, se
    /// cancela descartando el future.
    async fn recognize(
        &self,
        image: &OcrImage,
        lang: Option<Lang>,
    ) -> Result<OcrResult, ProviderError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_size_must_match_buffer() {
        assert!(OcrImage::new(2, 1, vec![0; 8]).is_ok());
        assert!(OcrImage::new(2, 1, vec![0; 7]).is_err());
        assert!(OcrImage::new(0, 1, vec![]).is_err());
        assert!(OcrImage::new(u32::MAX, u32::MAX, vec![]).is_err());
    }

    #[test]
    fn text_joins_lines_and_debug_hides_it() {
        let result = OcrResult {
            lines: vec![
                OcrLine {
                    text: "uno".into(),
                    bounds: None,
                },
                OcrLine {
                    text: "dos".into(),
                    bounds: None,
                },
            ],
            lang: None,
        };
        assert_eq!(result.text(), "uno\ndos");
        assert!(!format!("{result:?}").contains("uno"));
    }
}
