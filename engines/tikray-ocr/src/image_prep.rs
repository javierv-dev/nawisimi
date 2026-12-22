//! Preparación de la imagen antes del OCR.

use image::RgbImage;

/// Cuánto se amplía como máximo la imagen. El texto de pantalla es chico para el detector: con 2x
/// el banco de pruebas bajó el CER de 0,6 % a 0 % en las capturas (a 3x empeoraba).
pub const MAX_UPSCALE: f64 = 2.0;

/// Lado máximo con el que trabaja el detector (`max_side_len` de su configuración, ver
/// `recognizer.rs`). Una imagen más grande que esto, el detector la vuelve a reducir: ampliarla
/// más solo gasta memoria.
pub const DETECTOR_MAX_SIDE: u32 = 4000;

/// Píxeles máximos que se le dan al detector (2,5 MP). ONNX Runtime usa unos 170 MB por megapíxel
/// además de los 120 MB de base: con una captura 4K entera (8,3 MP, sin límite) el motor llegó a
/// 1737 MB de memoria física y 2291 MB privados; con este tope, a lo que dice la decisión 0011. Una
/// imagen que pasa del tope se reduce (un texto de 4K mide 16–32 px de alto, y reducido a 0,7 sigue
/// legible) y una chica se amplía hasta `MAX_UPSCALE` sin pasarse.
pub const MAX_PROCESSED_PIXELS: u64 = 2_500_000;

/// Factor con el que se procesa una imagen de `width` x `height`: `MAX_UPSCALE` como mucho, sin que
/// el resultado pase de `MAX_PROCESSED_PIXELS` ni de `DETECTOR_MAX_SIDE` por lado. Menor que 1 es
/// reducirla.
pub fn choose_scale(width: u32, height: u32) -> f32 {
    let (width, height) = (f64::from(width.max(1)), f64::from(height.max(1)));
    let by_pixels = (MAX_PROCESSED_PIXELS as f64 / (width * height)).sqrt();
    let by_side = f64::from(DETECTOR_MAX_SIDE) / width.max(height);
    MAX_UPSCALE.min(by_pixels).min(by_side) as f32
}

/// Tamaño de la imagen una vez aplicado `scale`, sin ceros.
pub fn scaled_size(width: u32, height: u32, scale: f32) -> (u32, u32) {
    let scaled = |side: u32| ((f64::from(side) * f64::from(scale)).round() as u32).max(1);
    (scaled(width), scaled(height))
}

/// Convierte píxeles BGRA (la captura de Windows) a RGB, sin el canal alfa. `None` si los bytes no
/// miden `width * height * 4`.
pub fn bgra_to_rgb(width: u32, height: u32, bgra: &[u8]) -> Option<RgbImage> {
    let pixels = (width as usize).checked_mul(height as usize)?;
    if bgra.len() != pixels.checked_mul(4)? {
        return None;
    }
    let mut rgb = Vec::with_capacity(pixels * 3);
    for pixel in bgra.as_chunks::<4>().0 {
        rgb.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
    }
    RgbImage::from_raw(width, height, rgb)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn small_captures_are_doubled() {
        assert_eq!(choose_scale(100, 20), 2.0);
        assert_eq!(choose_scale(1038, 245), 2.0);
        // El límite por lado: 2000 x 2 = 4000.
        assert_eq!(choose_scale(2000, 50), 2.0);
        assert_eq!(choose_scale(50, 2000), 2.0);
    }

    #[test]
    fn big_captures_are_enlarged_less_or_reduced_to_fit_the_pixel_budget() {
        // Pantalla Full HD (2,07 MP): apenas se amplía (hasta caber en 2,5 MP), no al doble.
        let full_hd = choose_scale(1920, 1080);
        assert!((1.09..1.11).contains(&full_hd), "{full_hd}");
        // Pantalla 4K (8,3 MP): reducida a poco más de la mitad.
        let uhd = choose_scale(3840, 2160);
        assert!((0.54..0.56).contains(&uhd), "{uhd}");
        // El límite por lado manda cuando es más estricto que los píxeles.
        let wide = choose_scale(3000, 100);
        assert!((1.33..1.34).contains(&wide), "{wide}");
        // Con cualquier tamaño, el resultado cabe en el presupuesto de píxeles y de lado.
        for (width, height) in [
            (1, 1),
            (640, 480),
            (1920, 1080),
            (3840, 2160),
            (8192, 3900),
            (5000, 5000),
        ] {
            let (w, h) = scaled_size(width, height, choose_scale(width, height));
            assert!(
                u64::from(w) * u64::from(h) <= MAX_PROCESSED_PIXELS + u64::from(w + h),
                "{width}x{height}"
            );
            assert!(w.max(h) <= DETECTOR_MAX_SIDE + 1, "{width}x{height}");
            assert!(w >= 1 && h >= 1);
        }
    }

    #[test]
    fn the_scaled_size_rounds_and_is_never_empty() {
        assert_eq!(scaled_size(100, 20, 2.0), (200, 40));
        assert_eq!(scaled_size(1920, 1080, 0.5), (960, 540));
        assert_eq!(scaled_size(3, 1, 0.1), (1, 1));
    }

    #[test]
    fn swaps_blue_and_red_and_drops_alpha() {
        let image = bgra_to_rgb(2, 1, &[1, 2, 3, 255, 10, 20, 30, 0]).unwrap();
        assert_eq!(image.dimensions(), (2, 1));
        assert_eq!(image.as_raw(), &[3, 2, 1, 30, 20, 10]);
    }

    #[test]
    fn rejects_bytes_that_do_not_match_the_size() {
        assert!(bgra_to_rgb(2, 2, &[0; 15]).is_none());
        assert!(bgra_to_rgb(2, 2, &[0; 17]).is_none());
        assert!(bgra_to_rgb(u32::MAX, u32::MAX, &[]).is_none());
    }
}
