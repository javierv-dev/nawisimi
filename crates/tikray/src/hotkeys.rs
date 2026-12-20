use std::cell::RefCell;
use std::rc::Rc;
use std::thread;
use std::time::{Duration, Instant};

use tikray_core::ocr::OcrImage;
use tikray_core::{Component, ProviderError};
use tikray_platform_windows::capture::Capture;
use tikray_platform_windows::hotkeys::{Hotkey, HotkeyListener};
use tikray_platform_windows::ocr::WindowsOcr;
use tikray_platform_windows::selection::{self, Method};

use crate::Notice;
use crate::views::capture_overlay::CaptureOverlayView;
use crate::views::main_window::MainWindowView;

/// Atajos del prototipo. Distintos de los de STranslate (Alt+G, Alt+D…) para poder compararlos con
/// los dos instalados. Se evita Ctrl+Alt: en teclados en español equivale a AltGr (AltGr+Q es @).
const OPEN_WINDOW: &str = "Alt+T";
/// Abre la ventana sin foco con el texto seleccionado en la app de origen.
const TRANSLATE_SELECTION: &str = "Alt+Shift+T";
/// Abre la capa para elegir una región de la pantalla y pasa su texto por el OCR.
const OCR_REGION: &str = "Alt+Shift+O";

thread_local! {
    // El aviso llega desde el hilo de escucha; las vistas (Rc) solo existen en el hilo de la UI.
    static VIEWS: RefCell<Option<Views>> = const { RefCell::new(None) };
}

pub struct Views {
    pub main: Rc<MainWindowView>,
    pub capture: Rc<CaptureOverlayView>,
}

#[derive(Clone, Copy)]
enum Action {
    OpenWindow,
    TranslateSelection,
    OcrRegion,
}

/// Registra los atajos. Devuelve `None` si no se pudo iniciar la escucha; un atajo ocupado por otra
/// app solo se informa por consola y los demás siguen funcionando.
pub fn register(views: Views) -> Option<HotkeyListener> {
    VIEWS.with(|cell| *cell.borrow_mut() = Some(views));

    // `actions[i]` es lo que hace el atajo `hotkeys[i]`.
    let mut hotkeys = Vec::new();
    let mut actions = Vec::new();
    for (text, action) in [
        (OPEN_WINDOW, Action::OpenWindow),
        (TRANSLATE_SELECTION, Action::TranslateSelection),
        (OCR_REGION, Action::OcrRegion),
    ] {
        match Hotkey::parse(text) {
            Ok(hotkey) => {
                hotkeys.push((text.to_owned(), hotkey));
                actions.push(action);
            }
            Err(error) => eprintln!("{error}"),
        }
    }

    let on_press = move |index: usize| match actions.get(index) {
        Some(Action::OpenWindow) => with_views_later(|views| views.main.show_at_cursor(true)),
        Some(Action::TranslateSelection) => {
            // Leer la selección bloquea (habla con la otra app): se hace en un hilo aparte para no
            // demorar otros atajos, y la ventana se abre con el resultado.
            thread::spawn(|| {
                let text = read_selection();
                with_views_later(move |views| views.main.show_source(text, Notice::NoSelection));
            });
        }
        Some(Action::OcrRegion) => with_views_later(|views| {
            if !views.main.is_visible() {
                views.capture.open();
                return;
            }
            // Si la ventana principal está abierta saldría en la foto: se oculta y se espera a que
            // Windows la quite de la pantalla.
            views.main.hide();
            slint::Timer::single_shot(Duration::from_millis(60), || {
                VIEWS.with(|cell| {
                    if let Some(views) = cell.borrow().as_ref() {
                        views.capture.open();
                    }
                });
            });
        }),
        None => {}
    };

    match HotkeyListener::start(hotkeys, on_press) {
        Ok((listener, failures)) => {
            for failure in failures {
                eprintln!("{failure}");
            }
            Some(listener)
        }
        Err(error) => {
            eprintln!("{error}");
            None
        }
    }
}

/// Ejecuta `action` con las vistas en el hilo de la UI.
fn with_views_later(action: impl FnOnce(&Views) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || {
        VIEWS.with(|cell| {
            if let Some(views) = cell.borrow().as_ref() {
                action(views);
            }
        });
    });
}

/// Vuelve a registrar los atajos con los de la configuración actual. La llama la ventana de
/// configuración después de guardarlos. Esqueleto: lo implementa la tarea de H6 (ventana
/// principal y atajos).
pub fn reload() {}

/// Abre la ventana principal con foco, desde cualquier hilo. La usa la instancia única cuando otra
/// copia de la app intenta arrancar.
pub fn open_main_window() {
    with_views_later(|views| views.main.show_at_cursor(true));
}

/// Pasa la región elegida por el OCR en un hilo aparte y abre la ventana con el texto. Como con la
/// selección, la consola informa idioma, tiempo y largo, pero no el texto. Por ahora se llama al
/// OCR de forma síncrona en ese hilo; H6 lo pasa al runtime con `OcrProvider::recognize`.
pub fn recognize_region(region: Capture) {
    thread::spawn(move || {
        let start = Instant::now();
        let (width, height) = (region.width, region.height);
        let result = OcrImage::try_from(region)
            .and_then(|image| WindowsOcr::new().recognize_blocking(&image, None));
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        let (text, notice) = match result {
            Ok(found) => {
                let text = found.text();
                let chars = text.chars().count();
                let lang = found.lang.map_or("?", |lang| lang.code());
                eprintln!("[ocr] {lang}, {width}x{height}, {ms:.1} ms, {chars} caracteres");
                let text = Some(text).filter(|text| !text.trim().is_empty());
                (text, Notice::NoTextRecognized)
            }
            Err(error) => {
                eprintln!("[ocr] {error}");
                let notice = match error {
                    ProviderError::NotInstalled {
                        component: Component::OcrLanguage,
                        ..
                    } => Notice::OcrUnavailable,
                    ProviderError::ImageTooLarge { .. } => Notice::ImageTooLarge,
                    _ => Notice::NoTextRecognized,
                };
                (None, notice)
            }
        };
        with_views_later(move |views| views.main.show_source(text, notice));
    });
}

/// Lee la selección e informa por consola el método y el tiempo, sin el texto: los logs no deben
/// guardar lo que el usuario selecciona. `TIKRAY_SELECTION=uia|clipboard` fuerza un método para
/// probarlo por separado.
fn read_selection() -> Option<String> {
    let start = Instant::now();
    let tag = |method| move |text: Option<String>| text.map(|text| (text, method));
    let result = match std::env::var("TIKRAY_SELECTION").as_deref() {
        Ok("uia") => selection::read_with_ui_automation().map(tag(Method::UiAutomation)),
        Ok("clipboard") => selection::read_with_clipboard().map(tag(Method::Clipboard)),
        _ => selection::read().map(|found| found.map(|found| (found.text, found.method))),
    };
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    match result {
        Ok(Some((text, method))) => {
            let chars = text.chars().count();
            eprintln!("[selección] {method:?}, {ms:.1} ms, {chars} caracteres");
            Some(text)
        }
        Ok(None) => {
            eprintln!("[selección] sin texto, {ms:.1} ms");
            None
        }
        Err(error) => {
            eprintln!("[selección] {error}");
            None
        }
    }
}
