//! Portapapeles: leer texto, y guardar y restaurar todo su contenido.
//!
//! El respaldo de Ctrl+C para leer la selección pisa el portapapeles del usuario; con
//! `Snapshot` se deja como estaba.
//!
//! Límites del respaldo: no se guardan los formatos privados de las apps (0x200–0x2FF), que solo
//! su dueña sabe interpretar, ni los que pasen de `MAX_FORMAT_BYTES` cada uno o de
//! `MAX_TOTAL_BYTES` en conjunto. Lo que pase el tope se pierde al restaurar: es preferible a
//! copiar cientos de megabytes (una imagen enorme, por ejemplo) por cada lectura de selección.
#![allow(unsafe_code)]

use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
    GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE,
};
use windows::core::w;

/// Cambia cada vez que alguien escribe en el portapapeles.
pub fn sequence_number() -> u32 {
    // SAFETY: sin argumentos ni efectos.
    unsafe { GetClipboardSequenceNumber() }
}

/// Número de secuencia con el que nawisimi dejó el portapapeles en su última escritura propia
/// (`write_text` o `Snapshot::restore`); 0 si aún no escribió. Sirve para distinguir lo que puso
/// nawisimi de lo que copió el usuario (ver `clipboard_watch`).
static OWN_SEQUENCE: AtomicU32 = AtomicU32::new(0);

/// Número de secuencia que dejó la última escritura de nawisimi en el portapapeles.
pub fn own_sequence() -> u32 {
    OWN_SEQUENCE.load(Ordering::Relaxed)
}

/// Si el contenido actual pide quedar fuera del historial o de la nube: lo marcan los gestores de
/// contraseñas al copiar una clave. Windows documenta tres formas: el formato
/// `ExcludeClipboardContentFromMonitorProcessing` (basta con que exista) y los formatos
/// `CanIncludeInClipboardHistory` y `CanUploadToCloudClipboard` con un DWORD en 0. Si no se puede
/// abrir el portapapeles para leer esos DWORD, se trata como excluido: es más seguro no usarlo.
pub fn is_excluded_from_history() -> bool {
    // SAFETY: consulta sin efectos; el formato se registra (o ya existía) por nombre.
    let exclude =
        unsafe { RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")) };
    // SAFETY: igual que arriba.
    if exclude != 0 && unsafe { IsClipboardFormatAvailable(exclude) }.is_ok() {
        return true;
    }
    let Ok(_open) = OpenGuard::open(None) else {
        return true;
    };
    [
        w!("CanIncludeInClipboardHistory"),
        w!("CanUploadToCloudClipboard"),
    ]
    .into_iter()
    .any(|name| {
        // SAFETY: el portapapeles está abierto por `_open`; el handle se lee solo mientras
        // sigue abierto.
        unsafe {
            let format = RegisterClipboardFormatW(name);
            if format == 0 {
                return false;
            }
            let Ok(handle) = GetClipboardData(format) else {
                return false;
            };
            read_global(HGLOBAL(handle.0), |size| size >= 4).is_some_and(|bytes| denies(&bytes))
        }
    })
}

/// Un DWORD en 0 al comienzo de los datos dice "no permitir".
fn denies(bytes: &[u8]) -> bool {
    bytes
        .first_chunk::<4>()
        .is_some_and(|dword| u32::from_le_bytes(*dword) == 0)
}

/// Tope de un formato. Los datos más grandes no se respaldan.
const MAX_FORMAT_BYTES: usize = 32 * 1024 * 1024;
/// Tope de todo el respaldo. Los formatos se toman en el orden del portapapeles (el de la app que
/// copió, normalmente de más a menos fiel); el que haría pasar el tope se omite.
const MAX_TOTAL_BYTES: usize = 64 * 1024 * 1024;

/// Si un formato de `size` bytes entra en el respaldo cuando ya hay `taken` bytes guardados.
fn fits(size: usize, taken: usize) -> bool {
    size <= MAX_FORMAT_BYTES && size <= MAX_TOTAL_BYTES.saturating_sub(taken)
}

/// Contenido completo del portapapeles en un momento dado.
pub struct Snapshot {
    formats: Vec<(u32, Vec<u8>)>,
}

impl Snapshot {
    /// Copia cada formato basado en memoria global (texto, HTML, RTF, imágenes DIB, archivos...).
    /// Los formatos que son objetos GDI se omiten: Windows vuelve a generar CF_BITMAP a partir de
    /// CF_DIB, y los demás (metarchivos, paletas) casi no se usan. Tampoco se copian los privados
    /// (0x200–0x2FF) ni los que superan los topes de tamaño (ver el módulo).
    pub fn take() -> Result<Self, windows::core::Error> {
        let _open = OpenGuard::open(None)?;
        let mut formats = Vec::new();
        let mut taken = 0usize;
        let mut format = 0;
        loop {
            // SAFETY: el portapapeles está abierto por `_open`.
            format = unsafe { EnumClipboardFormats(format) };
            if format == 0 {
                break;
            }
            if is_gdi_format(format) || is_private_format(format) {
                continue;
            }
            // SAFETY: el portapapeles sigue abierto por `_open`.
            let Ok(handle) = (unsafe { GetClipboardData(format) }) else {
                continue;
            };
            // SAFETY: los formatos que no son GDI se guardan en memoria global; el handle
            // pertenece al portapapeles y solo se lee mientras está abierto.
            if let Some(bytes) = unsafe { read_global(HGLOBAL(handle.0), |size| fits(size, taken)) }
            {
                taken += bytes.len();
                formats.push((format, bytes));
            }
        }
        Ok(Self { formats })
    }

    /// Deja el portapapeles como estaba al tomar la copia. `owner` debe ser una ventana: si el
    /// portapapeles se abre sin dueño, Windows rechaza `SetClipboardData`.
    pub fn restore(&self, owner: HWND) -> Result<(), windows::core::Error> {
        let mut open = OpenGuard::open_for_write(owner)?;
        // SAFETY: el portapapeles está abierto por `open` con un dueño.
        unsafe { EmptyClipboard()? };
        // Desde aquí el contenido es de nawisimi, aunque algún formato falle.
        open.mark_own = true;
        // Si el portapapeles estaba vacío, así debe quedar: ni formatos ni marcador.
        if self.formats.is_empty() {
            return Ok(());
        }
        // Un formato suelto que Windows rechaza no debe impedir restaurar los demás; solo es un
        // fallo si no se pudo devolver nada.
        let mut restored = 0;
        let mut last_error = None;
        for (format, bytes) in &self.formats {
            // SAFETY: el portapapeles sigue abierto con dueño.
            match unsafe { set_global(*format, bytes) } {
                Ok(()) => restored += 1,
                Err(error) => last_error = Some(error),
            }
        }
        // Evita que la restauración aparezca otra vez en el historial de Win+V. Es una mejora
        // cosmética: si falla, el contenido restaurado sigue bien.
        // SAFETY: ídem.
        unsafe {
            let exclude =
                RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing"));
            if exclude != 0 {
                let _ = set_global(exclude, &[0; 4]);
            }
        }
        match last_error {
            Some(error) if restored == 0 => Err(error),
            _ => Ok(()),
        }
    }
}

/// Texto del portapapeles, si tiene.
pub fn read_text() -> Result<Option<String>, windows::core::Error> {
    let _open = OpenGuard::open(None)?;
    // SAFETY: el portapapeles está abierto por `_open`.
    let Ok(handle) = (unsafe { GetClipboardData(u32::from(CF_UNICODETEXT.0)) }) else {
        return Ok(None);
    };
    // SAFETY: CF_UNICODETEXT es memoria global; el portapapeles sigue abierto por `_open`.
    let Some(bytes) = (unsafe { read_global(HGLOBAL(handle.0), |_| true) }) else {
        return Ok(None);
    };
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| u16::from_le_bytes(pair))
        .take_while(|&unit| unit != 0)
        .collect();
    Ok(Some(String::from_utf16_lossy(&units)))
}

/// Reemplaza el contenido del portapapeles por `text` (CF_UNICODETEXT). Los saltos de línea se
/// guardan como `\r\n`, que es lo que esperan Notepad y muchas apps de Windows. Bloquea hasta
/// unos 200 ms si otra app lo tiene abierto: no llamarla desde el hilo de la UI con mucha
/// frecuencia.
pub fn write_text(text: &str) -> Result<(), windows::core::Error> {
    let bytes = utf16_with_terminator(&to_crlf(text));
    // SetClipboardData exige que el portapapeles tenga dueño; esta ventana solo existe durante
    // la llamada.
    let owner = OwnerWindow::create()?;
    let mut open = OpenGuard::open_for_write(owner.0)?;
    // SAFETY: el portapapeles está abierto por `open` con un dueño.
    unsafe { EmptyClipboard()? };
    // Vaciado: desde aquí el contenido es de nawisimi, aunque escribir falle.
    open.mark_own = true;
    // SAFETY: sigue abierto con dueño.
    unsafe { set_global(u32::from(CF_UNICODETEXT.0), &bytes) }
}

/// Cambia cada `\n` suelto por `\r\n`; los `\r\n` que ya estaban quedan igual.
fn to_crlf(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut previous = '\0';
    for c in text.chars() {
        if c == '\n' && previous != '\r' {
            out.push('\r');
        }
        out.push(c);
        previous = c;
    }
    out
}

/// `text` en UTF-16 little endian terminado en cero, como lo pide CF_UNICODETEXT.
fn utf16_with_terminator(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// Ventana invisible, solo de mensajes, que hace de dueña del portapapeles. Se destruye al salir
/// del alcance, en el mismo hilo que la creó.
struct OwnerWindow(HWND);

impl OwnerWindow {
    fn create() -> Result<Self, windows::core::Error> {
        // SAFETY: la clase "STATIC" es del sistema; HWND_MESSAGE crea una ventana sin pantalla.
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                None,
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
        }?;
        Ok(Self(window))
    }
}

impl Drop for OwnerWindow {
    fn drop(&mut self) {
        // SAFETY: el HWND se creó en `create` y se destruye una sola vez.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

/// Cierra el portapapeles al salir del alcance.
struct OpenGuard {
    /// Al cerrar, anota el número de secuencia como propio (ver `OWN_SEQUENCE`). Quien escribe lo
    /// pone en `true` solo después de vaciar con éxito: si no, el contenido sigue siendo de otro.
    mark_own: bool,
}

impl OpenGuard {
    /// Para leer.
    fn open(owner: Option<HWND>) -> Result<Self, windows::core::Error> {
        Self::open_with(owner, false)
    }

    /// Para escribir, con dueño. `mark_own` lo pone quien escribe.
    fn open_for_write(owner: HWND) -> Result<Self, windows::core::Error> {
        Self::open_with(Some(owner), false)
    }

    /// Otra app puede tenerlo abierto un instante (por ejemplo, mientras copia): se reintenta.
    fn open_with(owner: Option<HWND>, mark_own: bool) -> Result<Self, windows::core::Error> {
        let mut attempt = 0;
        loop {
            // SAFETY: `owner` es una ventana válida o None.
            match unsafe { OpenClipboard(owner) } {
                Ok(()) => return Ok(Self { mark_own }),
                Err(error) if attempt >= 20 => return Err(error),
                Err(_) => {
                    attempt += 1;
                    thread::sleep(Duration::from_millis(10));
                }
            }
        }
    }
}

impl Drop for OpenGuard {
    fn drop(&mut self) {
        // SAFETY: se abrió en `open_with`.
        let _ = unsafe { CloseClipboard() };
        // Después de cerrar: Windows suma otro número al cerrar un portapapeles modificado (se
        // comprobó), y anotar antes dejaría el número propio siempre atrasado. El riesgo es que
        // otra app copie justo entre el cierre y esta lectura: su copia se tomaría por propia y
        // el respaldo de terminales no la vería esa vez.
        if self.mark_own {
            OWN_SEQUENCE.store(sequence_number(), Ordering::Relaxed);
        }
    }
}

fn is_gdi_format(format: u32) -> bool {
    // CF_BITMAP, CF_METAFILEPICT, CF_PALETTE, CF_ENHMETAFILE, CF_OWNERDISPLAY, CF_DSP* y CF_GDIOBJ*.
    matches!(
        format,
        2 | 3 | 9 | 14 | 0x80 | 0x82 | 0x83 | 0x8E | 0x300..=0x3FF
    )
}

/// Formatos privados de las apps (CF_PRIVATEFIRST..=CF_PRIVATELAST): su contenido puede apuntar a
/// recursos de la app que los puso, así que copiarlos como bytes no tiene sentido.
fn is_private_format(format: u32) -> bool {
    matches!(format, 0x200..=0x2FF)
}

/// Copia la memoria global si `accept` aprueba su tamaño (se consulta antes de copiar).
///
/// SAFETY: `memory` debe ser un HGLOBAL válido durante la llamada.
unsafe fn read_global(memory: HGLOBAL, accept: impl FnOnce(usize) -> bool) -> Option<Vec<u8>> {
    // SAFETY: GlobalLock da un puntero válido para `GlobalSize` bytes hasta el GlobalUnlock; la
    // copia termina antes de desbloquear.
    unsafe {
        let size = GlobalSize(memory);
        if !accept(size) {
            return None;
        }
        let pointer = GlobalLock(memory);
        if pointer.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(pointer.cast::<u8>(), size).to_vec();
        let _ = GlobalUnlock(memory);
        Some(bytes)
    }
}

/// SAFETY: el portapapeles debe estar abierto con un dueño.
unsafe fn set_global(format: u32, bytes: &[u8]) -> Result<(), windows::core::Error> {
    // SAFETY: `memory` se reserva y se bloquea aquí; la copia cabe porque se reservaron
    // `bytes.len()` bytes como mínimo.
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1))?;
        let pointer = GlobalLock(memory);
        if pointer.is_null() {
            let error = windows::core::Error::from_thread();
            let _ = GlobalFree(Some(memory));
            return Err(error);
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), pointer.cast::<u8>(), bytes.len());
        // GlobalUnlock devuelve "falso" al dejar de estar bloqueada (no es un error).
        let _ = GlobalUnlock(memory);
        // Si Windows acepta los datos, pasan a ser suyos; si no, hay que liberarlos.
        if let Err(error) = SetClipboardData(format, Some(HANDLE(memory.0))) {
            let _ = GlobalFree(Some(memory));
            return Err(error);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn private_and_gdi_formats_are_not_backed_up() {
        assert!(is_private_format(0x200) && is_private_format(0x2FF));
        assert!(!is_private_format(0x1FF) && !is_private_format(0x300));
        // CF_UNICODETEXT, CF_HDROP y un formato registrado (0xC000+) sí se respaldan.
        for format in [13, 15, 0xC123] {
            assert!(!is_private_format(format) && !is_gdi_format(format));
        }
        // Los GDI privados (0x300..=0x3FF) siguen fuera.
        assert!(is_gdi_format(0x300) && is_gdi_format(0x3FF));
    }

    #[test]
    fn text_is_utf16_with_a_terminator() {
        // «ñ» ocupa una unidad; «😀» (fuera del plano básico), dos.
        let bytes = utf16_with_terminator("ñ😀");
        assert_eq!(bytes, [0xF1, 0, 0x3D, 0xD8, 0x00, 0xDE, 0, 0]);
        assert_eq!(utf16_with_terminator(""), [0, 0]);
    }

    /// Toca el portapapeles real: guarda su contenido y lo restaura, pero se ignora por defecto
    /// para no interferir con el usuario mientras corren las pruebas. `cargo test -- --ignored`.
    #[test]
    #[ignore = "usa el portapapeles real"]
    fn written_text_can_be_read_back() {
        let owner = OwnerWindow::create().unwrap();
        let backup = Snapshot::take().unwrap();
        let result = write_text("nawisimi: prueba ñ 😀").and_then(|()| read_text());
        backup.restore(owner.0).unwrap();
        assert_eq!(result.unwrap().as_deref(), Some("nawisimi: prueba ñ 😀"));
    }

    #[test]
    fn line_breaks_become_crlf_without_doubling() {
        assert_eq!(to_crlf("a\nb"), "a\r\nb");
        assert_eq!(to_crlf("a\r\nb"), "a\r\nb");
        assert_eq!(to_crlf("a\r\nb\nc\n\nd"), "a\r\nb\r\nc\r\n\r\nd");
        assert_eq!(to_crlf("sin saltos ñ"), "sin saltos ñ");
        assert_eq!(to_crlf(""), "");
    }

    #[test]
    fn size_limits_apply_per_format_and_in_total() {
        assert!(fits(0, 0));
        assert!(fits(MAX_FORMAT_BYTES, 0));
        assert!(denies(&[0, 0, 0, 0]));
        assert!(!denies(&[1, 0, 0, 0]));
        assert!(!denies(&[0, 0]));
        assert!(!fits(MAX_FORMAT_BYTES + 1, 0));
        // Dos formatos de 32 MB llenan el total: un tercero, aunque sea chico, ya no entra.
        assert!(fits(MAX_FORMAT_BYTES, MAX_FORMAT_BYTES));
        assert!(!fits(1, MAX_TOTAL_BYTES));
        assert!(fits(1, MAX_TOTAL_BYTES - 1));
        assert!(!fits(2, MAX_TOTAL_BYTES - 1));
    }
}
