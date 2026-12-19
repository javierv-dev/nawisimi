use std::cell::RefCell;
use std::rc::Rc;

use tikray_platform_windows::hotkeys::{Hotkey, HotkeyListener};

use crate::views::main_window::MainWindowView;

/// Atajos del prototipo. Distintos de los de STranslate (Alt+G, Alt+D…) para poder compararlos con
/// los dos instalados. Se evita Ctrl+Alt: en teclados en español equivale a AltGr (AltGr+Q es @).
const OPEN_WINDOW: &str = "Alt+T";
const OPEN_WITHOUT_FOCUS: &str = "Alt+Shift+T";

thread_local! {
    // El aviso llega desde el hilo de escucha; la vista (Rc) solo existe en el hilo de la UI.
    static VIEW: RefCell<Option<Rc<MainWindowView>>> = const { RefCell::new(None) };
}

/// Registra los atajos. Devuelve `None` si no se pudo iniciar la escucha; un atajo ocupado por otra
/// app solo se informa por consola y los demás siguen funcionando.
pub fn register(view: Rc<MainWindowView>) -> Option<HotkeyListener> {
    VIEW.with(|cell| *cell.borrow_mut() = Some(view));

    // `takes_focus[i]` dice si el atajo `hotkeys[i]` abre la ventana con foco.
    let mut hotkeys = Vec::new();
    let mut takes_focus = Vec::new();
    for (text, focus) in [(OPEN_WINDOW, true), (OPEN_WITHOUT_FOCUS, false)] {
        match Hotkey::parse(text) {
            Ok(hotkey) => {
                hotkeys.push((text.to_owned(), hotkey));
                takes_focus.push(focus);
            }
            Err(error) => eprintln!("{error}"),
        }
    }

    let on_press = move |index: usize| {
        let take_focus = takes_focus.get(index).copied().unwrap_or(true);
        let _ = slint::invoke_from_event_loop(move || {
            VIEW.with(|cell| {
                if let Some(view) = cell.borrow().as_ref() {
                    view.show_at_cursor(take_focus);
                }
            });
        });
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
