//! Portapapeles: leer texto, y guardar y restaurar todo su contenido.
//!
//! El respaldo de Ctrl+C para leer la selección pisa el portapapeles del usuario; con
//! `Snapshot` se deja como estaba.
#![allow(unsafe_code)]

use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
    GetClipboardSequenceNumber, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::core::w;

/// Cambia cada vez que alguien escribe en el portapapeles.
pub fn sequence_number() -> u32 {
    // SAFETY: sin argumentos ni efectos.
    unsafe { GetClipboardSequenceNumber() }
}

/// Contenido completo del portapapeles en un momento dado.
pub struct Snapshot {
    formats: Vec<(u32, Vec<u8>)>,
}

impl Snapshot {
    /// Copia cada formato basado en memoria global (texto, HTML, RTF, imágenes DIB, archivos...).
    /// Los formatos que son objetos GDI se omiten: Windows vuelve a generar CF_BITMAP a partir de
    /// CF_DIB, y los demás (metarchivos, paletas) casi no se usan.
    pub fn take() -> Result<Self, windows::core::Error> {
        let _open = OpenGuard::open(None)?;
        let mut formats = Vec::new();
        let mut format = 0;
        loop {
            // SAFETY: el portapapeles está abierto por `_open`.
            format = unsafe { EnumClipboardFormats(format) };
            if format == 0 {
                break;
            }
            if is_gdi_format(format) {
                continue;
            }
            // SAFETY: ídem; el handle pertenece al portapapeles y solo se lee.
            if let Ok(handle) = unsafe { GetClipboardData(format) }
                && let Some(bytes) = unsafe { read_global(HGLOBAL(handle.0)) }
            {
                formats.push((format, bytes));
            }
        }
        Ok(Self { formats })
    }

    /// Deja el portapapeles como estaba al tomar la copia. `owner` debe ser una ventana: si el
    /// portapapeles se abre sin dueño, Windows rechaza `SetClipboardData`.
    pub fn restore(&self, owner: HWND) -> Result<(), windows::core::Error> {
        let _open = OpenGuard::open(Some(owner))?;
        // SAFETY: el portapapeles está abierto por `_open` con un dueño.
        unsafe { EmptyClipboard()? };
        for (format, bytes) in &self.formats {
            // SAFETY: ídem.
            unsafe { set_global(*format, bytes) };
        }
        // Evita que la restauración aparezca otra vez en el historial de Win+V.
        // SAFETY: ídem.
        unsafe {
            let exclude =
                RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing"));
            if exclude != 0 {
                set_global(exclude, &[0; 4]);
            }
        }
        Ok(())
    }
}

/// Texto del portapapeles, si tiene.
pub fn read_text() -> Result<Option<String>, windows::core::Error> {
    let _open = OpenGuard::open(None)?;
    // SAFETY: el portapapeles está abierto por `_open`.
    let Ok(handle) = (unsafe { GetClipboardData(u32::from(CF_UNICODETEXT.0)) }) else {
        return Ok(None);
    };
    // SAFETY: CF_UNICODETEXT es memoria global con UTF-16 terminado en 0.
    let Some(bytes) = (unsafe { read_global(HGLOBAL(handle.0)) }) else {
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

/// Cierra el portapapeles al salir del alcance.
struct OpenGuard;

impl OpenGuard {
    /// Otra app puede tenerlo abierto un instante (por ejemplo, mientras copia): se reintenta.
    fn open(owner: Option<HWND>) -> Result<Self, windows::core::Error> {
        let mut attempt = 0;
        loop {
            // SAFETY: `owner` es una ventana válida o None.
            match unsafe { OpenClipboard(owner) } {
                Ok(()) => return Ok(Self),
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
        // SAFETY: se abrió en `open`.
        let _ = unsafe { CloseClipboard() };
    }
}

fn is_gdi_format(format: u32) -> bool {
    // CF_BITMAP, CF_METAFILEPICT, CF_PALETTE, CF_ENHMETAFILE, CF_OWNERDISPLAY, CF_DSP* y CF_GDIOBJ*.
    matches!(
        format,
        2 | 3 | 9 | 14 | 0x80 | 0x82 | 0x83 | 0x8E | 0x300..=0x3FF
    )
}

/// SAFETY: `memory` debe ser un HGLOBAL válido durante la llamada.
unsafe fn read_global(memory: HGLOBAL) -> Option<Vec<u8>> {
    unsafe {
        let size = GlobalSize(memory);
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
unsafe fn set_global(format: u32, bytes: &[u8]) {
    unsafe {
        let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)) else {
            return;
        };
        let pointer = GlobalLock(memory);
        if pointer.is_null() {
            let _ = GlobalFree(Some(memory));
            return;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), pointer.cast::<u8>(), bytes.len());
        let _ = GlobalUnlock(memory);
        // Si Windows acepta los datos, pasan a ser suyos; si no, hay que liberarlos.
        if SetClipboardData(format, Some(HANDLE(memory.0))).is_err() {
            let _ = GlobalFree(Some(memory));
        }
    }
}
