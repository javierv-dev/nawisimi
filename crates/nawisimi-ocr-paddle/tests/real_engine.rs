//! Prueba con el motor de verdad (`nawisimi-ocr.exe`, ONNX Runtime y los modelos) sobre las capturas
//! de `imgs\` del repositorio. Está ignorada porque necesita el motor compilado y los modelos:
//!
//! ```text
//! .\engines\nawisimi-ocr\run-cargo.ps1 build --release
//! # copiar nawisimi-ocr.exe, models\ y las DLL de la CRT junto a target\release\nawisimi.exe (README)
//! cargo test -p nawisimi-ocr-paddle --test real_engine -- --ignored --nocapture
//! ```
//!
//! Busca el motor en `NAWISIMI_OCR_DIR` o, si no, en `target\release` del repositorio; si no está, o
//! no hay capturas, la prueba se salta. Comprueba el texto reconocido, que el segundo pedido
//! reutilice el proceso, que el motor termine solo tras la inactividad y, con eso, que la memoria
//! se libere (se muestra la que usa mientras trabaja).
#![allow(clippy::unwrap_used, unsafe_code)]

use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use nawisimi_core::ocr::OcrImage;
use nawisimi_ocr_paddle::{Locator, PaddleOcr, Timings, locate_in};

/// Lo que dicen las capturas (el banco de pruebas midió 0 % de CER en las cuatro).
const EXPECTED: [(&str, &str); 4] = [
    (
        "clipboard_2026-12-21_22-29.png",
        "My errand boy needs his reward.",
    ),
    (
        "clipboard_2026-12-21_22-31.png",
        "Bring me more information JAVIER.",
    ),
    (
        "clipboard_2026-12-21_22-43.png",
        "Correct. And I found something interesting.",
    ),
    (
        "clipboard_2026-12-21_22-43 (2).png",
        "The Cursed Arrival of the Spanish Fleet The natives speak of boats coming from a far away land. Many of the traveler's met their end while others moved ashore to be lost among the population of natives.",
    ),
];

fn engine_dir() -> PathBuf {
    std::env::var_os("NAWISIMI_OCR_DIR").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/release"),
        PathBuf::from,
    )
}

fn load(name: &str) -> Option<OcrImage> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../imgs")
        .join(name);
    let rgba = image::open(path).ok()?.to_rgba8();
    let (width, height) = rgba.dimensions();
    let bgra: Vec<u8> = rgba
        .pixels()
        .flat_map(|pixel| [pixel[2], pixel[1], pixel[0], pixel[3]])
        .collect();
    OcrImage::new(width, height, bgra).ok()
}

/// Memoria del proceso, en MB.
#[derive(Debug, Clone, Copy, Default)]
struct Memory {
    /// Memoria física ahora.
    working: f64,
    /// El máximo de memoria física desde que arrancó el proceso.
    peak_working: f64,
    /// Memoria privada que tiene reservada (lo que no comparte con otros procesos).
    private: f64,
}

fn memory(pid: u32) -> Memory {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    let mb = |bytes: usize| bytes as f64 / 1_048_576.0;
    // SAFETY: el handle se abre, se consulta con una estructura válida y se cierra aquí mismo.
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return Memory::default();
        };
        let mut counters = PROCESS_MEMORY_COUNTERS_EX::default();
        let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        let ok = GetProcessMemoryInfo(handle, (&raw mut counters).cast(), size).is_ok();
        let _ = CloseHandle(handle);
        if ok {
            Memory {
                working: mb(counters.WorkingSetSize),
                peak_working: mb(counters.PeakWorkingSetSize),
                private: mb(counters.PrivateUsage),
            }
        } else {
            Memory::default()
        }
    }
}

fn working_set_mb(pid: u32) -> f64 {
    memory(pid).working
}

fn is_alive(pid: u32) -> bool {
    use windows::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    // SAFETY: el handle se abre, se consulta y se cierra aquí mismo.
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else {
            return false;
        };
        let alive = WaitForSingleObject(handle, 0) == WAIT_TIMEOUT;
        let _ = CloseHandle(handle);
        alive
    }
}

#[test]
#[ignore = "necesita nawisimi-ocr.exe, los modelos y las capturas de imgs\\ (ver el comentario del archivo)"]
fn the_real_engine_reads_the_screenshots_reuses_its_process_and_frees_its_memory() {
    let dir = engine_dir();
    if let Err(missing) = locate_in(&dir) {
        eprintln!("sin motor en {} ({missing:?}): se salta", dir.display());
        return;
    }
    let images: Vec<(OcrImage, &str)> = EXPECTED
        .iter()
        .filter_map(|(name, expected)| load(name).map(|image| (image, *expected)))
        .collect();
    if images.is_empty() {
        eprintln!("sin capturas en imgs\\: se salta");
        return;
    }

    // Inactividad corta para no esperar 30 s en la prueba.
    let idle = Duration::from_secs(3);
    let timings = Timings {
        idle,
        ..Timings::default()
    };
    let ocr = PaddleOcr::with(Locator::Fixed(dir), timings);
    assert_eq!(ocr.unavailable(), None);

    let mut first_pid = None;
    let mut peak_mb = 0.0f64;
    for (index, (image, expected)) in images.iter().enumerate() {
        let start = Instant::now();
        let result = ocr.recognize_blocking(image, None).unwrap();
        let ms = start.elapsed().as_millis();
        let pid = ocr
            .engine_pid()
            .expect("el motor sigue vivo tras el pedido");
        let mb = working_set_mb(pid);
        peak_mb = peak_mb.max(mb);
        eprintln!(
            "captura {index}: {ms} ms, {} líneas, motor {pid} con {mb:.0} MB",
            result.lines.len()
        );
        let text = result
            .text()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(&text, expected);
        for line in &result.lines {
            let bounds = line.bounds.expect("el motor siempre da caja");
            assert!(bounds.x + bounds.width <= image.width());
            assert!(bounds.y + bounds.height <= image.height());
        }
        // Todos los pedidos van al mismo proceso.
        assert_eq!(*first_pid.get_or_insert(pid), pid);
    }
    let pid = first_pid.unwrap();
    assert!(
        peak_mb > 100.0,
        "el motor usó solo {peak_mb:.0} MB: ¿se cargaron los modelos?"
    );

    // Sin pedidos, el proceso termina solo y su memoria vuelve al sistema.
    let deadline = Instant::now() + idle + Duration::from_secs(10);
    while is_alive(pid) {
        assert!(
            Instant::now() < deadline,
            "el motor no terminó tras la inactividad"
        );
        thread::sleep(Duration::from_millis(100));
    }
    eprintln!("el motor {pid} terminó solo tras la inactividad (llegó a {peak_mb:.0} MB)");

    // Y el siguiente pedido lo vuelve a lanzar sin que se note.
    let (image, expected) = &images[0];
    let result = ocr.recognize_blocking(image, None).unwrap();
    assert_eq!(
        &result
            .text()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
        expected
    );
    assert_ne!(ocr.engine_pid(), Some(pid));
    ocr.shutdown();
    assert_eq!(ocr.engine_pid(), None);
}

/// Una captura de `width` x `height` hecha repitiendo `tile` (como una pantalla llena de texto).
fn mosaic(tile: &OcrImage, width: u32, height: u32) -> OcrImage {
    let (tile_width, tile_height) = (tile.width() as usize, tile.height() as usize);
    let mut bgra = vec![0u8; width as usize * height as usize * 4];
    for y in 0..height as usize {
        let source_row = (y % tile_height) * tile_width * 4;
        for x in 0..width as usize {
            let source = source_row + (x % tile_width) * 4;
            let target = (y * width as usize + x) * 4;
            bgra[target..target + 4].copy_from_slice(&tile.bgra()[source..source + 4]);
        }
    }
    OcrImage::new(width, height, bgra).unwrap()
}

/// Una pantalla 4K: el motor debe reconocerla sin pasarse de memoria. Se prueba una llena de
/// texto (la captura de 4 líneas repetida) y otra con una sola captura en un fondo liso. Imprime el
/// tiempo y la memoria; el tope de 1024 MB es el de la decisión 0011.
#[test]
#[ignore = "necesita nawisimi-ocr.exe, los modelos y las capturas de imgs\\ (ver el comentario del archivo)"]
fn a_4k_capture_stays_within_the_memory_budget() {
    const BUDGET_MB: f64 = 1024.0;
    let dir = engine_dir();
    if let Err(missing) = locate_in(&dir) {
        eprintln!("sin motor en {} ({missing:?}): se salta", dir.display());
        return;
    }
    let Some(paragraph) = load("clipboard_2026-12-21_22-43 (2).png") else {
        eprintln!("sin capturas en imgs\\: se salta");
        return;
    };
    let dense = mosaic(&paragraph, 3840, 2160);
    // Un fondo liso (el color de la esquina de la captura) con la captura en el centro.
    let mut sparse_bgra: Vec<u8> = paragraph.bgra()[..4].repeat(3840 * 2160);
    let (offset_x, offset_y) = (1400usize, 900usize);
    for y in 0..paragraph.height() as usize {
        let target = ((offset_y + y) * 3840 + offset_x) * 4;
        let source = y * paragraph.width() as usize * 4;
        let row = paragraph.width() as usize * 4;
        sparse_bgra[target..target + row].copy_from_slice(&paragraph.bgra()[source..source + row]);
    }
    let sparse = OcrImage::new(3840, 2160, sparse_bgra).unwrap();

    for (name, image) in [("llena de texto", dense), ("casi vacía", sparse)] {
        // Un motor nuevo para cada una: el máximo de memoria es de ese pedido.
        let ocr = PaddleOcr::with(Locator::Fixed(dir.clone()), Timings::default());
        let start = Instant::now();
        let result = ocr.recognize_blocking(&image, None).unwrap();
        let ms = start.elapsed().as_millis();
        let pid = ocr
            .engine_pid()
            .expect("el motor sigue vivo tras el pedido");
        let used = memory(pid);
        eprintln!(
            "4K {name}: {ms} ms (con lanzar el motor), {} líneas, memoria ahora {:.0} MB, máxima {:.0} MB, privada {:.0} MB",
            result.lines.len(),
            used.working,
            used.peak_working,
            used.private
        );
        assert!(!result.lines.is_empty(), "4K {name}: sin texto");
        assert!(
            used.peak_working <= BUDGET_MB && used.private <= BUDGET_MB,
            "4K {name}: {:.0} MB de memoria máxima y {:.0} MB privados pasan de {BUDGET_MB} MB",
            used.peak_working,
            used.private
        );
        ocr.shutdown();
    }
}
