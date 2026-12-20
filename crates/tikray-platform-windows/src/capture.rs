//! Captura de pantalla con GDI.
//!
//! GDI basta para una foto fija de un monitor (~20 ms) y no pide permisos. Windows.Graphics.Capture
//! solo haría falta para capturar ventanas tapadas o video.
#![allow(unsafe_code)]

use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleBitmap,
    CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, HBITMAP, HDC,
    ReleaseDC, SRCCOPY, SelectObject,
};

use crate::popup::Rect;

/// Imagen capturada, en BGRA de 8 bits (el formato de GDI y del OCR de Windows), sin relleno
/// entre filas.
#[derive(Clone)]
pub struct Capture {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

impl Capture {
    /// Recorta la región, en píxeles de la imagen. Ajusta lo que se sale de los bordes; `None` si
    /// queda vacía.
    pub fn crop(&self, x: i32, y: i32, width: i32, height: i32) -> Option<Capture> {
        let left = x.clamp(0, self.width as i32) as usize;
        let top = y.clamp(0, self.height as i32) as usize;
        // `saturating_add`: una región con valores extremos no debe desbordar el i32.
        let right = x.saturating_add(width).clamp(0, self.width as i32) as usize;
        let bottom = y.saturating_add(height).clamp(0, self.height as i32) as usize;
        if right <= left || bottom <= top {
            return None;
        }
        let stride = self.width as usize * 4;
        let mut bgra = Vec::with_capacity((right - left) * (bottom - top) * 4);
        for row in top..bottom {
            bgra.extend_from_slice(&self.bgra[row * stride + left * 4..row * stride + right * 4]);
        }
        Some(Capture {
            width: (right - left) as u32,
            height: (bottom - top) as u32,
            bgra,
        })
    }
}

impl Capture {
    /// Dos copias en RGBA (el orden de Slint): la foto tal cual y la foto a media luz, para la capa
    /// de captura. Vive aquí y no en la app porque este crate se compila optimizado también en debug.
    pub fn to_rgba_with_dimmed(&self) -> (Vec<u8>, Vec<u8>) {
        let mut clear = Vec::with_capacity(self.bgra.len());
        let mut dimmed = Vec::with_capacity(self.bgra.len());
        for &[b, g, r, _] in self.bgra.as_chunks::<4>().0 {
            clear.extend_from_slice(&[r, g, b, 255]);
            dimmed.extend_from_slice(&[r / 2, g / 2, b / 2, 255]);
        }
        (clear, dimmed)
    }
}

/// DC de la pantalla entera; se libera al salir del alcance.
struct ScreenDc(HDC);

impl ScreenDc {
    fn get() -> Result<Self, windows::core::Error> {
        // SAFETY: GetDC(None) no recibe punteros; devuelve un DC nulo si falla.
        let dc = unsafe { GetDC(None) };
        if dc.is_invalid() {
            return Err(windows::core::Error::from_thread());
        }
        Ok(Self(dc))
    }
}

impl Drop for ScreenDc {
    fn drop(&mut self) {
        // SAFETY: el DC viene de GetDC(None) y se libera una sola vez.
        unsafe { ReleaseDC(None, self.0) };
    }
}

/// DC en memoria; se borra al salir del alcance.
struct MemoryDc(HDC);

impl MemoryDc {
    fn compatible_with(screen: &ScreenDc) -> Result<Self, windows::core::Error> {
        // SAFETY: `screen.0` es un DC válido mientras viva `screen`.
        let dc = unsafe { CreateCompatibleDC(Some(screen.0)) };
        if dc.is_invalid() {
            return Err(windows::core::Error::from_thread());
        }
        Ok(Self(dc))
    }
}

impl Drop for MemoryDc {
    fn drop(&mut self) {
        // SAFETY: el DC viene de CreateCompatibleDC y se borra una sola vez.
        let _ = unsafe { DeleteDC(self.0) };
    }
}

/// Bitmap de GDI; se borra al salir del alcance (no debe estar seleccionado en ningún DC).
struct Bitmap(HBITMAP);

impl Bitmap {
    fn compatible_with(
        screen: &ScreenDc,
        width: i32,
        height: i32,
    ) -> Result<Self, windows::core::Error> {
        // SAFETY: `screen.0` es un DC válido mientras viva `screen`. Falla (bitmap nulo) si la
        // región es demasiado grande para la memoria de GDI.
        let bitmap = unsafe { CreateCompatibleBitmap(screen.0, width, height) };
        if bitmap.is_invalid() {
            return Err(windows::core::Error::from_thread());
        }
        Ok(Self(bitmap))
    }
}

impl Drop for Bitmap {
    fn drop(&mut self) {
        // SAFETY: el bitmap viene de CreateCompatibleBitmap y se borra una sola vez.
        let _ = unsafe { DeleteObject(self.0.into()) };
    }
}

/// Captura un rectángulo de la pantalla, en píxeles físicos del escritorio virtual.
pub fn capture_rect(rect: Rect) -> Result<Capture, windows::core::Error> {
    let (width, height) = (rect.width(), rect.height());
    if width <= 0 || height <= 0 {
        return Err(windows::core::Error::from_hresult(
            windows::Win32::Foundation::E_INVALIDARG,
        ));
    }
    let mut bgra = vec![0u8; width as usize * height as usize * 4];
    let screen = ScreenDc::get()?;
    let memory = MemoryDc::compatible_with(&screen)?;
    let bitmap = Bitmap::compatible_with(&screen, width, height)?;

    // SAFETY: los tres objetos GDI son válidos mientras vivan sus guardas, que se liberan al salir
    // (también si alguna llamada falla).
    unsafe {
        let previous = SelectObject(memory.0, bitmap.0.into());
        if previous.is_invalid() {
            return Err(windows::core::Error::from_thread());
        }
        // CAPTUREBLT incluye las ventanas en capas (menús, tooltips, ventanas transparentes).
        let copied = BitBlt(
            memory.0,
            0,
            0,
            width,
            height,
            Some(screen.0),
            rect.left,
            rect.top,
            SRCCOPY | CAPTUREBLT,
        );
        // GetDIBits exige que el bitmap no esté seleccionado en un DC; además hay que devolver el
        // objeto anterior antes de borrar el DC.
        SelectObject(memory.0, previous);
        copied?;

        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // negativo: filas de arriba hacia abajo
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // `bgra` tiene exactamente `width * height * 4` bytes, lo que GetDIBits escribe.
        let lines = GetDIBits(
            memory.0,
            bitmap.0,
            0,
            height as u32,
            Some(bgra.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        if lines != height {
            return Err(windows::core::Error::from_thread());
        }
    }
    // GDI deja el canal alfa en 0: se marca opaco para mostrarla y para el OCR.
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel[3] = 255;
    }
    Ok(Capture {
        width: width as u32,
        height: height as u32,
        bgra,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Imagen de 3x2 donde cada píxel guarda su índice en el primer byte.
    fn sample() -> Capture {
        let bgra = (0..6u8).flat_map(|index| [index, 0, 0, 255]).collect();
        Capture {
            width: 3,
            height: 2,
            bgra,
        }
    }

    #[test]
    fn crops_inside() {
        let crop = sample()
            .crop(1, 0, 2, 2)
            .map(|c| (c.width, c.height, c.bgra));
        let expected = [1, 2, 4, 5].iter().flat_map(|&i| [i, 0, 0, 255]).collect();
        assert_eq!(crop, Some((2, 2, expected)));
    }

    #[test]
    fn extreme_regions_do_not_overflow() {
        let crop = sample()
            .crop(1, 0, i32::MAX, i32::MAX)
            .map(|c| (c.width, c.height));
        assert_eq!(crop, Some((2, 2)));
        assert!(sample().crop(i32::MIN, i32::MIN, 1, 1).is_none());
    }

    #[test]
    fn clamps_to_edges_and_rejects_empty() {
        let crop = sample().crop(-5, 1, 100, 100).map(|c| (c.width, c.height));
        assert_eq!(crop, Some((3, 1)));
        assert!(sample().crop(3, 0, 2, 2).is_none());
        assert!(sample().crop(0, 0, 0, 2).is_none());
    }

    /// Ignorada en la CI: necesita una sesión con escritorio. Captura 4x4 píxeles de la esquina.
    #[test]
    #[ignore]
    fn captures_a_small_rect_of_the_screen() {
        let rect = Rect {
            left: 0,
            top: 0,
            right: 4,
            bottom: 4,
        };
        let capture = capture_rect(rect).ok();
        assert_eq!(capture.as_ref().map(|c| (c.width, c.height)), Some((4, 4)));
        assert!(capture.is_some_and(|c| c.bgra.as_chunks::<4>().0.iter().all(|p| p[3] == 255)));
    }
}
