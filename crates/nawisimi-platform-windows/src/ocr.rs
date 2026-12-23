//! OCR de Windows (`Windows.Media.Ocr`) como `OcrProvider`.
//!
//! Reconoce los idiomas que tienen instalado el paquete de OCR de Windows. Sin `unsafe`: windows-rs
//! expone las APIs de WinRT como código seguro.
//!
//! La espera de WinRT (`join`) bloquea el hilo. Por eso `recognize` la hace dentro de
//! `spawn_blocking`: no frena ni el hilo de la UI ni los de tokio. Quien no tenga un runtime a mano
//! puede llamar a `recognize_blocking` desde su propio hilo. `recognize` solo se puede llamar
//! dentro de un runtime de tokio: `spawn_blocking` entra en pánico sin él.

use nawisimi_core::ocr::{Bounds, OcrImage, OcrLine, OcrProvider, OcrResult};
use nawisimi_core::{Component, Lang, ProviderError};
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Security::Cryptography::CryptographicBuffer;

use crate::capture::Capture;
use crate::utf8;

/// Id estable: está guardado en la configuración y el historial.
pub const ID: &str = "windows-ocr";

/// Factores de ampliación previos al reconocimiento, del preferido al último recurso. A 3x el OCR
/// recupera palabras que a 2x pierde (por ejemplo, la primera de un subtítulo con letra decorativa)
/// y solo cuesta unos 15 ms más en una captura chica; si no cabe, se prueba 2x.
const UPSCALES: [u32; 2] = [3, 2];
/// Píxeles máximos de la imagen ya ampliada (unos 16 MP, 64 MB en BGRA). Una región grande que
/// cabe en el límite por lado también pasaría de cientos de megabytes al doble de ancho y alto.
const MAX_UPSCALED_PIXELS: u64 = 16_000_000;

/// Factor de ampliación para una imagen de `width` x `height`: el primero de `UPSCALES` con el
/// que la imagen ampliada cabe en el límite por lado de WinRT (`max`) y en `MAX_UPSCALED_PIXELS`;
/// si ninguno cabe, 1.
fn choose_scale(width: u32, height: u32, max: u32) -> u32 {
    let fits = |scale: u32| {
        let (scaled_width, scaled_height) = (
            u64::from(width) * u64::from(scale),
            u64::from(height) * u64::from(scale),
        );
        scaled_width <= u64::from(max)
            && scaled_height <= u64::from(max)
            && scaled_width * scaled_height <= MAX_UPSCALED_PIXELS
    };
    UPSCALES.into_iter().find(|&scale| fits(scale)).unwrap_or(1)
}

#[derive(Debug, Clone, Copy, Default)]
pub struct WindowsOcr;

impl WindowsOcr {
    pub const fn new() -> Self {
        Self
    }

    /// Lo mismo que `OcrProvider::recognize`, pero bloqueando el hilo que llama. No usar desde el
    /// hilo de la UI. No necesita un runtime de tokio: es la variante para hilos propios.
    pub fn recognize_blocking(
        &self,
        image: &OcrImage,
        lang: Option<Lang>,
    ) -> Result<OcrResult, ProviderError> {
        let engine = create_engine(lang)?;
        let max = OcrEngine::MaxImageDimension().map_err(system)?;
        if image.width() > max || image.height() > max {
            return Err(ProviderError::ImageTooLarge { max });
        }
        // El texto de interfaz (11-12 pt) es chico para el OCR de Windows: ampliado confunde menos
        // letras ("año" y no "ano", "el" y no "eI"). Solo si sigue dentro del límite por lado y de
        // píxeles totales.
        let scale = choose_scale(image.width(), image.height(), max);
        let (width, height) = (image.width() * scale, image.height() * scale);
        let upscaled;
        let pixels = if scale > 1 {
            upscaled = upscale(image.width(), image.height(), image.bgra(), scale);
            upscaled.as_slice()
        } else {
            image.bgra()
        };

        let buffer = CryptographicBuffer::CreateFromByteArray(pixels).map_err(system)?;
        let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
            &buffer,
            BitmapPixelFormat::Bgra8,
            // `width` y `height` no pasan de `max`, que es chico (unos 10 000).
            width as i32,
            height as i32,
        )
        .map_err(system)?;
        let result = engine
            .RecognizeAsync(&bitmap)
            .and_then(|operation| operation.join())
            .map_err(system)?;

        let mut lines = Vec::new();
        for line in result.Lines().map_err(system)? {
            let text = utf8(&line.Text().map_err(system)?);
            let mut rects = Vec::new();
            for word in line.Words().map_err(system)? {
                let rect = word.BoundingRect().map_err(system)?;
                rects.push((rect.X, rect.Y, rect.Width, rect.Height));
            }
            lines.push(OcrLine {
                text,
                bounds: union_bounds(&rects, scale, image.width(), image.height()),
            });
        }
        let lang = engine
            .RecognizerLanguage()
            .and_then(|language| language.LanguageTag())
            .ok()
            .and_then(|tag| Lang::from_code(&utf8(&tag)));
        Ok(OcrResult { lines, lang })
    }
}

#[async_trait::async_trait]
impl OcrProvider for WindowsOcr {
    fn id(&self) -> &'static str {
        ID
    }

    fn display_name(&self) -> &str {
        "Windows OCR"
    }

    fn returns_boxes(&self) -> bool {
        true
    }

    fn available_langs(&self) -> Vec<Lang> {
        langs_from_tags(&installed_tags())
    }

    /// Debe llamarse dentro de un runtime de tokio, porque usa `spawn_blocking` (sin runtime entra
    /// en pánico). Fuera de uno, usar `recognize_blocking`.
    ///
    /// Cancelar descartando el future no detiene el reconocimiento que ya empezó (unos 100 ms);
    /// solo se ignora su resultado.
    async fn recognize(
        &self,
        image: &OcrImage,
        lang: Option<Lang>,
    ) -> Result<OcrResult, ProviderError> {
        // `spawn_blocking` pide datos propios: la imagen se copia una vez.
        let image = image.clone();
        let provider = *self;
        tokio::task::spawn_blocking(move || provider.recognize_blocking(&image, lang))
            .await
            .map_err(|error| ProviderError::System(format!("falló la tarea del OCR: {error}")))?
    }
}

/// `Capture` ya viene en BGRA sin relleno, igual que `OcrImage`: se mueve el búfer sin copiarlo.
impl TryFrom<Capture> for OcrImage {
    type Error = ProviderError;

    fn try_from(capture: Capture) -> Result<Self, Self::Error> {
        OcrImage::new(capture.width, capture.height, capture.bgra)
    }
}

fn system(error: windows::core::Error) -> ProviderError {
    ProviderError::System(error.message())
}

/// Etiquetas BCP-47 de los idiomas con OCR instalado (`es-MX`, `en-US`…). Vacío si Windows falla.
fn installed_tags() -> Vec<String> {
    let Ok(languages) = OcrEngine::AvailableRecognizerLanguages() else {
        return Vec::new();
    };
    languages
        .into_iter()
        .filter_map(|language| language.LanguageTag().ok())
        .map(|tag| utf8(&tag))
        .collect()
}

/// Los idiomas de la app que cubren esas etiquetas, sin repetir (`es-MX` y `es-ES` son uno) y en el
/// orden en que Windows los informa.
fn langs_from_tags(tags: &[String]) -> Vec<Lang> {
    let mut langs = Vec::new();
    for lang in tags.iter().filter_map(|tag| Lang::from_code(tag)) {
        if !langs.contains(&lang) {
            langs.push(lang);
        }
    }
    langs
}

fn create_engine(lang: Option<Lang>) -> Result<OcrEngine, ProviderError> {
    let not_installed = ProviderError::NotInstalled {
        component: Component::OcrLanguage,
        lang,
    };
    // Windows entrega un objeto nulo (que windows-rs convierte en error) si no hay idioma
    // disponible: ese error significa "falta el paquete", no un fallo del sistema.
    match lang {
        None => OcrEngine::TryCreateFromUserProfileLanguages().map_err(|_| not_installed),
        Some(wanted) => {
            let language = OcrEngine::AvailableRecognizerLanguages()
                .map_err(system)?
                .into_iter()
                .find(|language| {
                    language
                        .LanguageTag()
                        .ok()
                        .is_some_and(|tag| Lang::from_code(&utf8(&tag)) == Some(wanted))
                })
                .ok_or_else(|| not_installed.clone())?;
            OcrEngine::TryCreateFromLanguage(&language).map_err(|_| not_installed)
        }
    }
}

/// Une las cajas de las palabras (x, y, ancho, alto, en píxeles de la imagen ampliada) en la caja
/// de la línea, ya a la escala de la imagen original. WinRT no da la caja de la línea, solo la de
/// cada palabra.
fn union_bounds(
    words: &[(f32, f32, f32, f32)],
    scale: u32,
    width: u32,
    height: u32,
) -> Option<Bounds> {
    let mut words = words.iter();
    let &(x, y, w, h) = words.next()?;
    let (mut left, mut top, mut right, mut bottom) = (x, y, x + w, y + h);
    for &(x, y, w, h) in words {
        left = left.min(x);
        top = top.min(y);
        right = right.max(x + w);
        bottom = bottom.max(y + h);
    }
    scale_bounds((left, top, right, bottom), scale, width, height)
}

/// Pasa una caja (izquierda, arriba, derecha, abajo) de la imagen ampliada a la original: redondea
/// hacia afuera para no cortar letras y la recorta a la imagen. `None` si queda vacía.
fn scale_bounds(
    (left, top, right, bottom): (f32, f32, f32, f32),
    scale: u32,
    width: u32,
    height: u32,
) -> Option<Bounds> {
    let factor = scale as f32;
    // Los casts de f32 a u32 saturan: un negativo o NaN queda en 0.
    let x0 = ((left / factor).floor() as u32).min(width);
    let y0 = ((top / factor).floor() as u32).min(height);
    let x1 = ((right / factor).ceil() as u32).min(width);
    let y1 = ((bottom / factor).ceil() as u32).min(height);
    (x1 > x0 && y1 > y0).then(|| Bounds {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
    })
}

/// Amplía `factor` veces con interpolación bilineal: cada píxel nuevo promedia sus vecinos
/// originales, así los bordes de las letras quedan suaves en vez de escalonados. `bgra` debe medir
/// `width * height * 4` (lo garantiza `OcrImage`).
fn upscale(width: u32, height: u32, bgra: &[u8], factor: u32) -> Vec<u8> {
    let (width, height) = (width as usize, height as usize);
    let step = factor as f32;
    let (new_width, new_height) = (width * factor as usize, height * factor as usize);
    let mut out = vec![0u8; new_width * new_height * 4];
    let source =
        |x: usize, y: usize, channel: usize| f32::from(bgra[(y * width + x) * 4 + channel]);
    for y in 0..new_height {
        // Centro del píxel nuevo en coordenadas de la imagen original.
        let sy = ((y as f32 + 0.5) / step - 0.5).clamp(0.0, (height - 1) as f32);
        let (y0, fy) = (sy.floor() as usize, sy.fract());
        let y1 = (y0 + 1).min(height - 1);
        for x in 0..new_width {
            let sx = ((x as f32 + 0.5) / step - 0.5).clamp(0.0, (width - 1) as f32);
            let (x0, fx) = (sx.floor() as usize, sx.fract());
            let x1 = (x0 + 1).min(width - 1);
            for channel in 0..4 {
                let top = source(x0, y0, channel) * (1.0 - fx) + source(x1, y0, channel) * fx;
                let bottom = source(x0, y1, channel) * (1.0 - fx) + source(x1, y1, channel) * fx;
                out[(y * new_width + x) * 4 + channel] =
                    (top * (1.0 - fy) + bottom * fy).round() as u8;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn tags(list: &[&str]) -> Vec<String> {
        list.iter().map(|tag| (*tag).to_owned()).collect()
    }

    #[test]
    fn maps_windows_tags_to_langs_without_repeats() {
        let installed = tags(&["es-MX", "en-US", "es-ES", "zh-Hans-CN", "xx-XX"]);
        assert_eq!(
            langs_from_tags(&installed),
            [Lang::Spanish, Lang::English, Lang::ChineseSimplified]
        );
        assert!(langs_from_tags(&[]).is_empty());
    }

    #[test]
    fn capture_converts_to_ocr_image() {
        let capture = Capture {
            width: 2,
            height: 1,
            bgra: vec![1, 2, 3, 255, 4, 5, 6, 255],
        };
        let image = OcrImage::try_from(capture).unwrap();
        assert_eq!((image.width(), image.height()), (2, 1));
        assert_eq!(image.bgra(), [1, 2, 3, 255, 4, 5, 6, 255]);

        let broken = Capture {
            width: 2,
            height: 2,
            bgra: vec![0; 4],
        };
        assert!(OcrImage::try_from(broken).is_err());
    }

    #[test]
    fn scales_boxes_back_to_the_original_image() {
        // Caja de 21x11 en la imagen ampliada: sale redondeada hacia afuera en la original.
        assert_eq!(
            scale_bounds((20.0, 10.0, 41.0, 21.0), 2, 100, 50),
            Some(Bounds {
                x: 10,
                y: 5,
                width: 11,
                height: 6
            })
        );
        // Sin ampliación, las cajas quedan como están.
        assert_eq!(
            scale_bounds((3.0, 4.0, 13.0, 9.0), 1, 100, 50),
            Some(Bounds {
                x: 3,
                y: 4,
                width: 10,
                height: 5
            })
        );
    }

    #[test]
    fn clamps_boxes_to_the_image_and_rejects_empty_ones() {
        assert_eq!(
            scale_bounds((-10.0, -4.0, 500.0, 300.0), 2, 100, 50),
            Some(Bounds {
                x: 0,
                y: 0,
                width: 100,
                height: 50
            })
        );
        assert_eq!(scale_bounds((300.0, 0.0, 400.0, 10.0), 2, 100, 50), None);
        assert_eq!(scale_bounds((5.0, 5.0, 5.0, 9.0), 1, 100, 50), None);
        assert_eq!(
            scale_bounds((f32::NAN, 0.0, 10.0, 10.0), 1, 100, 50).map(|b| b.x),
            Some(0)
        );
    }

    #[test]
    fn line_box_is_the_union_of_its_words() {
        let words = [(10.0, 20.0, 30.0, 10.0), (50.0, 18.0, 20.0, 14.0)];
        assert_eq!(
            union_bounds(&words, 2, 200, 100),
            Some(Bounds {
                x: 5,
                y: 9,
                width: 30,
                height: 7
            })
        );
        assert_eq!(union_bounds(&[], 2, 200, 100), None);
    }

    #[test]
    fn upscale_doubles_size_and_keeps_flat_colors() {
        let image = [10, 20, 30, 255, 10, 20, 30, 255];
        let big = upscale(2, 1, &image, 2);
        assert_eq!(big.len(), 4 * 2 * 4);
        let bigger = upscale(2, 1, &image, 3);
        assert_eq!(bigger.len(), 6 * 3 * 4);
        assert!(
            bigger
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| *p == [10, 20, 30, 255])
        );
        assert!(
            big.as_chunks::<4>()
                .0
                .iter()
                .all(|p| *p == [10, 20, 30, 255])
        );
    }

    /// Una imagen de 1x1 se amplía sin salirse de los bordes.
    #[test]
    fn upscale_handles_a_single_pixel() {
        assert_eq!(upscale(1, 1, &[1, 2, 3, 4], 3).len(), 36);
    }

    #[test]
    fn upscales_only_when_the_result_stays_within_the_limits() {
        // Por lado: 3x hasta 3333 px con un límite de 10 000; luego 2x hasta 5000; luego nada.
        assert_eq!(choose_scale(3_333, 100, 10_000), 3);
        assert_eq!(choose_scale(4_000, 100, 10_000), 2);
        assert_eq!(choose_scale(5_000, 100, 10_000), 2);
        assert_eq!(choose_scale(5_001, 100, 10_000), 1);
        // Por píxeles: 1333x1333 a 3x son 16 MP; 2000x2000 solo cabe a 2x (justo el tope).
        assert_eq!(choose_scale(1_333, 1_333, 10_000), 3);
        assert_eq!(choose_scale(2_000, 2_000, 10_000), 2);
        assert_eq!(choose_scale(2_001, 2_000, 10_000), 1);
        // Una región de 4800x4800 cabe por lado y no por píxeles.
        assert_eq!(choose_scale(4_800, 4_800, 10_000), 1);
        // Sin desbordar con dimensiones enormes.
        assert_eq!(choose_scale(u32::MAX, u32::MAX, u32::MAX), 1);
    }

    #[test]
    fn provider_identity() {
        let ocr = WindowsOcr::new();
        assert_eq!(ocr.id(), "windows-ocr");
        assert!(ocr.returns_boxes());
    }

    /// Ignoradas en la CI: dependen de los paquetes de OCR instalados en Windows.
    #[test]
    #[ignore]
    fn lists_installed_languages() {
        let langs = WindowsOcr::new().available_langs();
        assert!(!langs.is_empty(), "no hay idiomas con OCR instalados");
    }

    #[test]
    #[ignore]
    fn recognizes_blank_image_with_user_languages() {
        let image = OcrImage::new(64, 32, vec![255; 64 * 32 * 4]).unwrap();
        let result = WindowsOcr::new().recognize_blocking(&image, None).unwrap();
        assert!(result.text().trim().is_empty());
    }

    #[test]
    #[ignore]
    fn missing_language_reports_not_installed() {
        let ocr = WindowsOcr::new();
        let image = OcrImage::new(8, 8, vec![255; 8 * 8 * 4]).unwrap();
        let missing = Lang::ALL
            .into_iter()
            .find(|lang| !ocr.available_langs().contains(lang))
            .unwrap();
        assert_eq!(
            ocr.recognize_blocking(&image, Some(missing)).unwrap_err(),
            ProviderError::NotInstalled {
                component: Component::OcrLanguage,
                lang: Some(missing)
            }
        );
    }

    #[test]
    #[ignore]
    fn rejects_images_over_the_limit() {
        let ocr = WindowsOcr::new();
        let max = OcrEngine::MaxImageDimension().unwrap();
        let image = OcrImage::new(max + 1, 1, vec![0; (max as usize + 1) * 4]).unwrap();
        assert_eq!(
            ocr.recognize_blocking(&image, None).unwrap_err(),
            ProviderError::ImageTooLarge { max }
        );
    }

    #[tokio::test]
    #[ignore]
    async fn recognizes_through_the_async_trait() {
        let ocr = WindowsOcr::new();
        let image = OcrImage::new(64, 32, vec![255; 64 * 32 * 4]).unwrap();
        let result = ocr.recognize(&image, None).await.unwrap();
        assert!(result.lines.is_empty());
    }

    /// Dibuja `text` en negro sobre blanco con GDI, para probar el OCR con texto de verdad.
    #[allow(unsafe_code)]
    fn render_text(text: &str, width: i32, height: i32) -> OcrImage {
        use windows::Win32::Foundation::COLORREF;
        use windows::Win32::Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleBitmap, CreateCompatibleDC,
            CreateFontW, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, PatBlt,
            ReleaseDC, SelectObject, SetBkMode, SetTextColor, TRANSPARENT, TextOutW, WHITENESS,
        };
        use windows::core::w;

        let mut bgra = vec![0u8; width as usize * height as usize * 4];
        // SAFETY: objetos GDI creados y liberados aquí; `bgra` tiene el tamaño que escribe GetDIBits.
        unsafe {
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(Some(screen));
            let bitmap = CreateCompatibleBitmap(screen, width, height);
            let old_bitmap = SelectObject(dc, bitmap.into());
            let _ = PatBlt(dc, 0, 0, width, height, WHITENESS);
            let font = CreateFontW(
                48,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                windows::Win32::Graphics::Gdi::DEFAULT_CHARSET,
                windows::Win32::Graphics::Gdi::OUT_DEFAULT_PRECIS,
                windows::Win32::Graphics::Gdi::CLIP_DEFAULT_PRECIS,
                windows::Win32::Graphics::Gdi::CLEARTYPE_QUALITY,
                0,
                w!("Arial"),
            );
            let old_font = SelectObject(dc, font.into());
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, COLORREF(0));
            let units: Vec<u16> = text.encode_utf16().collect();
            let _ = TextOutW(dc, 20, 10, &units);
            SelectObject(dc, old_font);
            SelectObject(dc, old_bitmap);
            let mut info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            GetDIBits(
                dc,
                bitmap,
                0,
                height as u32,
                Some(bgra.as_mut_ptr().cast()),
                &mut info,
                DIB_RGB_COLORS,
            );
            let _ = DeleteObject(font.into());
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(dc);
            ReleaseDC(None, screen);
        }
        for pixel in bgra.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
        OcrImage::new(width as u32, height as u32, bgra).unwrap()
    }

    /// Texto real: comprueba el reconocimiento y que las cajas caigan donde se dibujó (a la escala
    /// de la imagen original, no de la ampliada). Usa el primer idioma con OCR instalado; el texto
    /// es latino, así que sirve con los idiomas de alfabeto latino.
    #[test]
    #[ignore]
    fn recognizes_rendered_text_with_boxes_in_original_scale() {
        let ocr = WindowsOcr::new();
        let Some(lang) = ocr
            .available_langs()
            .into_iter()
            .find(|lang| matches!(lang, Lang::Spanish | Lang::English))
        else {
            return; // sin OCR en español o inglés no hay nada que comprobar
        };
        let image = render_text("Hola Mundo", 400, 90);
        let result = ocr.recognize_blocking(&image, Some(lang)).unwrap();
        assert_eq!(result.lang, Some(lang));
        assert!(
            result.text().contains("Hola"),
            "largo: {}",
            result.text().len()
        );
        let bounds = result.lines[0].bounds.unwrap();
        // Dibujado desde (20, 10): la caja tiene que estar cerca y dentro de la imagen original.
        assert!(bounds.x >= 10 && bounds.x <= 40, "{bounds:?}");
        assert!(bounds.y >= 5 && bounds.y <= 40, "{bounds:?}");
        assert!(
            bounds.width > 150 && bounds.x + bounds.width <= 400,
            "{bounds:?}"
        );
        assert!(
            bounds.height > 20 && bounds.y + bounds.height <= 90,
            "{bounds:?}"
        );
    }
}
