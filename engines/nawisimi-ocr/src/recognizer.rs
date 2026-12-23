//! El reconocimiento: detección y lectura de texto con PP-OCRv5 sobre ONNX Runtime (`oar-ocr`).

use std::path::Path;

use image::imageops::{self, FilterType};
use nawisimi_ocr_protocol::{DETECTION_MODEL, DICTIONARY, Line, RECOGNITION_MODEL};
use oar_ocr::predictors::TextDetectionConfig;
use oar_ocr::prelude::{OAROCR, OAROCRBuilder};
use oar_ocr::processors::LimitType;

use crate::image_prep::{self, DETECTOR_MAX_SIDE};
use crate::layout::{self, Region};

/// Lado mínimo al que el detector lleva la imagen (`limit_side_len` con `LimitType::Min`).
const DETECTOR_MIN_SIDE: u32 = 64;

pub struct Recognizer {
    ocr: OAROCR,
}

impl Recognizer {
    /// Carga los tres archivos de `models`. Tarda unos 300 ms y reserva la memoria de ONNX Runtime,
    /// que no se devuelve hasta que el proceso termine.
    pub fn load(models: &Path) -> Result<Self, String> {
        // La configuración del pipeline general de PaddleOCR (lado mínimo 64, máximo 4000): con la
        // de `oar-ocr` por defecto (lado máximo 960) las capturas grandes perdían letras.
        let detection = TextDetectionConfig {
            limit_side_len: Some(DETECTOR_MIN_SIDE),
            limit_type: Some(LimitType::Min),
            max_side_len: Some(DETECTOR_MAX_SIDE),
            ..TextDetectionConfig::default()
        };
        let ocr = OAROCRBuilder::new(
            models.join(DETECTION_MODEL),
            models.join(RECOGNITION_MODEL),
            models.join(DICTIONARY),
        )
        .text_detection_config(detection)
        .build()
        .map_err(|error| format!("no se pudieron cargar los modelos: {error}"))?;
        Ok(Self { ocr })
    }

    /// Reconoce el texto de una imagen BGRA y lo devuelve por líneas, con cajas en píxeles de esa
    /// imagen (no de la ampliada).
    pub fn recognize(&self, width: u32, height: u32, bgra: &[u8]) -> Result<Vec<Line>, String> {
        let rgb = image_prep::bgra_to_rgb(width, height, bgra)
            .ok_or("los bytes no coinciden con el tamaño de la imagen")?;
        // Se amplía si es chica y se reduce si es grande (ver `image_prep::MAX_PROCESSED_PIXELS`).
        let (scaled_width, scaled_height) =
            image_prep::scaled_size(width, height, image_prep::choose_scale(width, height));
        let input = if (scaled_width, scaled_height) == (width, height) {
            rgb
        } else {
            imageops::resize(&rgb, scaled_width, scaled_height, FilterType::CatmullRom)
        };
        // El factor real, ya redondeado el tamaño: con él las cajas vuelven a la imagen original.
        let scale = scaled_width as f32 / width as f32;

        let pages = self
            .ocr
            .predict(std::slice::from_ref(&input))
            .map_err(|error| format!("falló el reconocimiento: {error}"))?;
        let regions = pages
            .into_iter()
            .flat_map(|page| page.text_regions)
            .filter_map(|region| {
                let bounds = &region.bounding_box;
                Some(Region {
                    text: region.text?.to_string(),
                    confidence: region.confidence.unwrap_or(0.0),
                    x0: bounds.x_min(),
                    y0: bounds.y_min(),
                    x1: bounds.x_max(),
                    y1: bounds.y_max(),
                })
            })
            .filter(layout::keep)
            .collect();
        Ok(layout::to_lines(regions, scale, width, height))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::path::PathBuf;

    use super::*;

    /// Carpeta con `models\`: `NAWISIMI_OCR_DIR` o, si no, `target\release` de este repositorio.
    fn models_dir() -> PathBuf {
        let base = std::env::var_os("NAWISIMI_OCR_DIR").map_or_else(
            || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/release"),
            PathBuf::from,
        );
        base.join(nawisimi_ocr_protocol::MODELS_DIR_NAME)
    }

    /// Lo que dicen las capturas de `imgs\` (el banco de pruebas midió 0 % de CER en las cuatro), por
    /// nombre de archivo sin extensión. Una captura que no está en la lista solo debe dar texto.
    const EXPECTED: [(&str, &str); 4] = [
        (
            "clipboard_2026-12-21_22-29",
            "My errand boy needs his reward.",
        ),
        (
            "clipboard_2026-12-21_22-31",
            "Bring me more information JAVIER.",
        ),
        (
            "clipboard_2026-12-21_22-43",
            "Correct. And I found something interesting.",
        ),
        (
            "clipboard_2026-12-21_22-43 (2)",
            "The Cursed Arrival of the Spanish Fleet The natives speak of boats coming from a far away land. Many of the traveler's met their end while others moved ashore to be lost among the population of natives.",
        ),
    ];

    #[test]
    #[ignore = "necesita los modelos (NAWISIMI_OCR_DIR o target\\release\\models) y imgs\\ del repositorio"]
    fn reads_the_sample_screenshots() {
        let images = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../imgs");
        let models = models_dir();
        let Ok(entries) = std::fs::read_dir(&images) else {
            eprintln!("sin imgs\\: no hay nada que comprobar");
            return;
        };
        if !models.join(DETECTION_MODEL).is_file() {
            eprintln!(
                "sin modelos en {}: no hay nada que comprobar",
                models.display()
            );
            return;
        }
        let recognizer = Recognizer::load(&models).unwrap();
        let mut checked = 0;
        for path in entries.flatten().map(|entry| entry.path()) {
            if path.extension().is_none_or(|extension| extension != "png") {
                continue;
            }
            let rgb = oar_ocr::prelude::load_image(&path).unwrap();
            let (width, height) = rgb.dimensions();
            let bgra: Vec<u8> = rgb
                .pixels()
                .flat_map(|pixel| [pixel[2], pixel[1], pixel[0], 255])
                .collect();
            let lines = recognizer.recognize(width, height, &bgra).unwrap();
            let text = lines
                .iter()
                .map(|line| line.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            assert!(!text.trim().is_empty(), "sin texto en {}", path.display());
            for line in &lines {
                assert!(line.x + line.width <= width && line.y + line.height <= height);
            }
            let stem = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or("");
            if let Some((_, expected)) = EXPECTED.iter().find(|(name, _)| *name == stem) {
                assert_eq!(
                    text.split_whitespace().collect::<Vec<_>>().join(" "),
                    *expected,
                    "{stem}"
                );
            }
            checked += 1;
        }
        assert!(checked > 0, "imgs\\ no tiene PNG");
    }
}
