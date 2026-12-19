use std::cell::RefCell;
use std::rc::Rc;
use std::thread;
use std::time::Instant;

use tikray_platform_windows::hotkeys::{Hotkey, HotkeyListener};
use tikray_platform_windows::selection::{self, Method};

use crate::views::main_window::MainWindowView;

/// Atajos del prototipo. Distintos de los de STranslate (Alt+G, Alt+D…) para poder compararlos con
/// los dos instalados. Se evita Ctrl+Alt: en teclados en español equivale a AltGr (AltGr+Q es @).
const OPEN_WINDOW: &str = "Alt+T";
/// Abre la ventana sin foco con el texto seleccionado en la app de origen.
const TRANSLATE_SELECTION: &str = "Alt+Shift+T";

thread_local! {
    // El aviso llega desde el hilo de escucha; la vista (Rc) solo existe en el hilo de la UI.
    static VIEW: RefCell<Option<Rc<MainWindowView>>> = const { RefCell::new(None) };
}

#[derive(Clone, Copy)]
enum Action {
    OpenWindow,
    TranslateSelection,
}

/// Registra los atajos. Devuelve `None` si no se pudo iniciar la escucha; un atajo ocupado por otra
/// app solo se informa por consola y los demás siguen funcionando.
pub fn register(view: Rc<MainWindowView>) -> Option<HotkeyListener> {
    VIEW.with(|cell| *cell.borrow_mut() = Some(view));

    // `actions[i]` es lo que hace el atajo `hotkeys[i]`.
    let mut hotkeys = Vec::new();
    let mut actions = Vec::new();
    for (text, action) in [
        (OPEN_WINDOW, Action::OpenWindow),
        (TRANSLATE_SELECTION, Action::TranslateSelection),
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
        Some(Action::OpenWindow) => with_view_later(|view| view.show_at_cursor(true)),
        Some(Action::TranslateSelection) => {
            // Leer la selección bloquea (habla con la otra app): se hace en un hilo aparte para no
            // demorar otros atajos, y la ventana se abre con el resultado.
            thread::spawn(|| {
                let text = read_selection();
                with_view_later(move |view| view.show_selection(text));
            });
        }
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

/// Ejecuta `action` con la vista en el hilo de la UI.
fn with_view_later(action: impl FnOnce(&Rc<MainWindowView>) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || {
        VIEW.with(|cell| {
            if let Some(view) = cell.borrow().as_ref() {
                action(view);
            }
        });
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
