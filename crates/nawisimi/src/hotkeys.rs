//! Atajos globales de la configuración y lo que hace cada uno.

use std::cell::RefCell;
use std::rc::Rc;
use std::thread;
use std::time::{Duration, Instant};

use nawisimi_core::ocr::OcrImage;
use nawisimi_core::{Component, ProviderError};
use nawisimi_platform_windows::capture::Capture;
use nawisimi_platform_windows::clipboard;
use nawisimi_platform_windows::hotkeys::{Hotkey, HotkeyError, HotkeyListener};
use nawisimi_platform_windows::selection::{self, Method};

use crate::Notice;
use crate::app;
use crate::i18n::{tr, tr_args};
use crate::ocr::Recognition;
use crate::views::capture_overlay::CaptureOverlayView;
use crate::views::main_window::MainWindowView;

thread_local! {
    // El aviso llega desde el hilo de escucha; las vistas (Rc) solo existen en el hilo de la UI.
    static VIEWS: RefCell<Option<Views>> = const { RefCell::new(None) };
    // La escucha vive aquí: soltarla libera los atajos, y `reload` lo hace antes de registrar los
    // nuevos.
    static LISTENER: RefCell<Option<HotkeyListener>> = const { RefCell::new(None) };
    // Lo que falló en el último registro: el aviso se vuelve a escribir si cambia el idioma.
    static LAST_FAILURES: RefCell<(Vec<HotkeyError>, bool)> = const { RefCell::new((Vec::new(), false)) };
}

pub struct Views {
    pub main: Rc<MainWindowView>,
    pub capture: Rc<CaptureOverlayView>,
}

#[derive(Clone, Copy)]
enum Action {
    OpenWindow,
    TranslateSelection,
    OcrCapture,
}

/// Guarda las vistas y registra los atajos de la configuración. Un atajo que no se puede registrar
/// (por ejemplo, porque otra app lo usa) se avisa en la ventana principal y los demás siguen.
pub fn register(views: Views) {
    VIEWS.with(|cell| *cell.borrow_mut() = Some(views));
    apply();
}

/// Atajos que no se pudieron registrar tras [`reload`].
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Unregistered {
    /// Los atajos rechazados, como los escribió el usuario (`Alt+Shift+T`).
    pub shortcuts: Vec<String>,
    /// No arrancó la escucha: ningún atajo funciona.
    pub listener_failed: bool,
}

impl Unregistered {
    pub fn is_empty(&self) -> bool {
        self.shortcuts.is_empty() && !self.listener_failed
    }
}

/// Vuelve a registrar los atajos con los de la configuración actual y dice cuáles fallaron. La
/// llama la ventana de configuración después de guardarlos: solo desde el hilo de la UI, porque la
/// escucha vive en ese hilo.
pub fn reload() -> Unregistered {
    apply()
}

/// Suelta los atajos hasta el próximo [`reload`]. Mientras el usuario elige uno pulsándolo, Windows
/// se quedaría con los ya registrados y la ventana de configuración no los recibiría. Hilo de la UI.
pub fn suspend() {
    LISTENER.with(|cell| cell.borrow_mut().take());
}

/// Hilo de la UI: (re)crea la escucha según `AppConfig::shortcuts`.
fn apply() -> Unregistered {
    // Primero se suelta la escucha anterior: sus atajos quedan libres para registrarlos de nuevo.
    LISTENER.with(|cell| cell.borrow_mut().take());

    let shortcuts = app::core().config().shortcuts;
    // `actions[i]` es lo que hace el atajo `hotkeys[i]`. Un texto vacío es «sin atajo».
    let mut hotkeys = Vec::new();
    let mut actions = Vec::new();
    let mut failures: Vec<HotkeyError> = Vec::new();
    for (text, action) in [
        (&shortcuts.open_window, Action::OpenWindow),
        (&shortcuts.translate_selection, Action::TranslateSelection),
        (&shortcuts.ocr_capture, Action::OcrCapture),
    ] {
        if text.trim().is_empty() {
            continue;
        }
        match Hotkey::parse(text) {
            Ok(hotkey) => {
                hotkeys.push((text.clone(), hotkey));
                actions.push(action);
            }
            Err(error) => failures.push(error),
        }
    }

    let mut listener_error = None;
    if !hotkeys.is_empty() {
        let on_press = move |index: usize| {
            if let Some(action) = actions.get(index) {
                run(*action);
            }
        };
        match HotkeyListener::start(hotkeys, on_press) {
            Ok((listener, unavailable)) => {
                failures.extend(unavailable);
                LISTENER.with(|cell| *cell.borrow_mut() = Some(listener));
            }
            Err(error) => listener_error = Some(error),
        }
    }

    for failure in &failures {
        tracing::warn!("{failure}");
    }
    if let Some(error) = &listener_error {
        tracing::warn!("{error}");
    }
    let listener_failed = listener_error.is_some();
    let unregistered = Unregistered {
        shortcuts: failures.iter().filter_map(failed_shortcut).collect(),
        listener_failed,
    };
    LAST_FAILURES.with(|cell| *cell.borrow_mut() = (failures, listener_failed));
    show_warning();
    unregistered
}

/// Vuelve a escribir el aviso de la ventana principal, por ejemplo tras cambiar el idioma de la
/// interfaz. Hilo de la UI.
pub fn refresh_warning() {
    show_warning();
}

fn show_warning() {
    let warning = LAST_FAILURES.with(|cell| {
        let (failures, listener_failed) = &*cell.borrow();
        warning_text(failures, *listener_failed)
    });
    VIEWS.with(|cell| {
        if let Some(views) = cell.borrow().as_ref() {
            views.main.set_shortcut_warning(&warning);
        }
    });
}

/// Texto del atajo que falló; `None` si el error no es de un atajo en particular.
fn failed_shortcut(failure: &HotkeyError) -> Option<String> {
    match failure {
        HotkeyError::Invalid(text) => Some(text.clone()),
        HotkeyError::Unavailable { hotkey, .. } => Some(hotkey.clone()),
        HotkeyError::Thread(_) => None,
    }
}

/// Mensaje para la ventana principal; vacío si todo se registró bien.
fn warning_text(failures: &[HotkeyError], listener_failed: bool) -> String {
    if listener_failed {
        return tr(
            "No se pudo iniciar la escucha de atajos. Reinicia nawisimi; si sigue igual, revisa la configuración.",
        );
    }
    let names: Vec<&str> = failures
        .iter()
        .map(|failure| match failure {
            HotkeyError::Invalid(text) => text.as_str(),
            HotkeyError::Unavailable { hotkey, .. } => hotkey.as_str(),
            HotkeyError::Thread(_) => "?",
        })
        .collect();
    match names.as_slice() {
        [] => String::new(),
        [one] => tr_args(
            "No se pudo registrar el atajo {}: otra aplicación lo usa o no es válido. Cámbialo en la configuración.",
            &[one],
        ),
        many => tr_args(
            "No se pudieron registrar los atajos {}: otra aplicación los usa o no son válidos. Cámbialos en la configuración.",
            &[&many.join(", ")],
        ),
    }
}

/// Lo que hace un atajo. Corre en el hilo de escucha.
fn run(action: Action) {
    match action {
        Action::OpenWindow => open_main_window(),
        Action::TranslateSelection => {
            // Leer la selección bloquea (habla con la otra app): se hace en un hilo aparte para no
            // demorar otros atajos, y la ventana se abre con el resultado.
            thread::spawn(|| {
                let found = read_selection();
                with_views_later(move |views| match found {
                    Found::Text(text) => views.main.show_source(Some(text), Notice::None),
                    Found::RecentClipboard { text, age } => {
                        views.main.show_clipboard_source(text, age);
                    }
                    Found::Nothing(notice) => views.main.show_source(None, notice),
                });
            });
        }
        Action::OcrCapture => start_capture(),
    }
}

/// Abre la capa para elegir una región. Si la ventana principal está abierta saldría en la foto: se
/// oculta y se espera a que Windows la quite de la pantalla.
fn start_capture() {
    with_views_later(|views| {
        if !views.main.is_visible() {
            views.capture.open();
            return;
        }
        views.main.hide();
        slint::Timer::single_shot(Duration::from_millis(60), || {
            VIEWS.with(|cell| {
                if let Some(views) = cell.borrow().as_ref() {
                    views.capture.open();
                }
            });
        });
    });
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

/// Abre la ventana principal con foco, desde cualquier hilo. La usa la instancia única cuando otra
/// copia de la app intenta arrancar.
pub fn open_main_window() {
    with_views_later(|views| views.main.show_centered(true));
}

/// Pasa la región elegida por el OCR (en el runtime, sin bloquear la UI), copia el texto al
/// portapapeles y abre la ventana con él en la entrada, ya traducido. La consola informa idioma,
/// tiempo y largo, pero no el texto.
pub fn recognize_region(region: Capture) {
    let core = app::core();
    core.runtime().spawn(async move {
        let start = Instant::now();
        let (width, height) = (region.width, region.height);
        let recognition = match OcrImage::try_from(region) {
            Ok(image) => core.recognize_text(&image).await,
            Err(error) => Recognition {
                result: Err(error),
                used_fallback: false,
            },
        };
        let used_fallback = recognition.used_fallback;
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        let (text, notice) = match recognition.result {
            Ok(found) => {
                let text = found.text();
                let chars = text.chars().count();
                let lang = found.lang.map_or("?", |lang| lang.code());
                tracing::info!(
                    lang,
                    width,
                    height,
                    ms,
                    chars,
                    used_fallback,
                    "OCR terminado"
                );
                let text = Some(text).filter(|text| !text.trim().is_empty());
                (text, Notice::NoTextRecognized)
            }
            Err(error) => {
                tracing::warn!(kind = app::error_kind(&error), "OCR fallido");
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

        // El portapapeles puede esperar a otra app: se escribe fuera del hilo de la UI.
        let mut copied = false;
        if let Some(text) = text.clone() {
            let result = tokio::task::spawn_blocking(move || clipboard::write_text(&text)).await;
            copied = matches!(result, Ok(Ok(())));
            if !copied {
                tracing::warn!("no se pudo copiar el texto reconocido al portapapeles");
            }
        }

        with_views_later(move |views| {
            views
                .main
                .show_recognized(text, copied, notice, used_fallback);
        });
    });
}

/// Resultado de leer la selección.
enum Found {
    Text(String),
    /// Terminal sin selección visible: el texto salió del portapapeles, copiado hace `age`.
    RecentClipboard {
        text: String,
        age: Duration,
    },
    /// Sin texto; el aviso dice qué hacer.
    Nothing(Notice),
}

/// Lee la selección e informa por consola el método y el tiempo, sin el texto: los logs no deben
/// guardar lo que el usuario selecciona. `NAWISIMI_SELECTION=uia|clipboard|recent` fuerza un método
/// para probarlo por separado.
fn read_selection() -> Found {
    let start = Instant::now();
    let tag = |method| move |text: Option<String>| text.map(|text| (text, method));
    let result = match std::env::var("NAWISIMI_SELECTION").as_deref() {
        Ok("uia") => selection::read_with_ui_automation().map(tag(Method::UiAutomation)),
        Ok("clipboard") => selection::read_with_clipboard().map(tag(Method::Clipboard)),
        Ok("recent") => selection::read_recent_clipboard()
            .map(|found| found.map(|(text, age)| (text, Method::RecentClipboard { age }))),
        _ => selection::read().map(|found| found.map(|found| (found.text, found.method))),
    };
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    match result {
        Ok(Some((text, method))) => {
            let chars = text.chars().count();
            tracing::info!(?method, ms, chars, "selección leída");
            match method {
                Method::RecentClipboard { age } => Found::RecentClipboard { text, age },
                _ => Found::Text(text),
            }
        }
        Ok(None) => {
            tracing::info!(ms, "selección sin texto");
            Found::Nothing(no_text_notice())
        }
        Err(error) => {
            tracing::warn!("no se pudo leer la selección: {error}");
            Found::Nothing(no_text_notice())
        }
    }
}

/// Aviso cuando no hay texto. En una terminal la selección no se puede leer (ni enviar Ctrl+C): hay
/// que copiar el texto antes.
fn no_text_notice() -> Notice {
    if selection::foreground_is_terminal() {
        Notice::NoSelectionTerminal
    } else {
        Notice::NoSelection
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warning_names_the_shortcuts_that_failed() {
        assert_eq!(warning_text(&[], false), "");
        let one = [HotkeyError::Unavailable {
            hotkey: "Alt+T".into(),
            reason: "ocupado".into(),
        }];
        assert!(warning_text(&one, false).contains("Alt+T"));
        let two = [one[0].clone(), HotkeyError::Invalid("Zeta".into())];
        let message = warning_text(&two, false);
        assert!(message.contains("Alt+T, Zeta"));
        assert!(!warning_text(&[], true).is_empty());
    }

    #[test]
    fn the_warning_follows_the_interface_language() {
        let failures = [
            HotkeyError::Invalid("Zeta".into()),
            HotkeyError::Invalid("Ctrl+".into()),
        ];
        crate::i18n::with_lang(crate::i18n::UiLang::English, || {
            assert!(
                warning_text(&failures[..1], false)
                    .starts_with("Couldn't register the shortcut Zeta:")
            );
            assert!(warning_text(&failures, false).contains("shortcuts Zeta, Ctrl+:"));
            assert!(warning_text(&[], true).starts_with("Couldn't start listening"));
        });
    }
}
