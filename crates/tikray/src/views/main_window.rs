use std::cell::Cell;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use slint::winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent};
use slint::{ComponentHandle, PhysicalPosition, Timer};
use tikray_core::{Orchestrator, TranslateEvent, Update};
use tikray_platform_windows::popup;

use crate::{MainWindow, Notice, translation};

/// Tamaño de la ventana en píxeles lógicos; debe coincidir con `main-window.slint`.
const LOGICAL_SIZE: (f32, f32) = (420.0, 320.0);

pub struct MainWindowView {
    ui: MainWindow,
    /// Se conoce después de que Slint crea la ventana nativa, en el primer `show`.
    hwnd: Cell<Option<isize>>,
    takes_focus: Cell<bool>,
    /// `None` si no hay proveedor configurado.
    translator: Option<Arc<Orchestrator>>,
    /// Petición cuyos eventos se muestran; los de peticiones anteriores se descartan. Atómico porque
    /// lo leen los callbacks, que deben poder enviarse entre hilos.
    current_request: Arc<AtomicU64>,
}

impl MainWindowView {
    pub fn new(translator: Option<Arc<Orchestrator>>) -> Result<Rc<Self>, slint::PlatformError> {
        let view = Rc::new(Self {
            ui: MainWindow::new()?,
            hwnd: Cell::new(None),
            takes_focus: Cell::new(false),
            translator,
            current_request: Arc::new(AtomicU64::new(0)),
        });

        let weak = Rc::downgrade(&view);
        view.ui
            .on_close_clicked(move || with_view(&weak, |view| view.hide()));
        let weak = Rc::downgrade(&view);
        view.ui.on_translate_clicked(move || {
            with_view(&weak, |view| {
                view.translate(view.ui.get_source_text().to_string());
            });
        });
        let weak = Rc::downgrade(&view);
        view.ui
            .on_speak_clicked(move || with_view(&weak, |view| view.speak()));

        // Con foco, la ventana se comporta como un menú: se oculta al hacer clic en otra app.
        let weak = Rc::downgrade(&view);
        view.ui.window().on_winit_window_event(move |_, event| {
            if let WindowEvent::Focused(false) = event {
                with_view(&weak, |view| {
                    if view.takes_focus.get() {
                        view.hide();
                    }
                });
            }
            EventResult::Propagate
        });

        Ok(view)
    }

    /// Muestra la ventana junto al cursor. Con `take_focus == false`, la app de origen conserva el
    /// foco y su selección.
    pub fn show_at_cursor(self: &Rc<Self>, take_focus: bool) {
        if let Some(monitor) = popup::cursor_monitor() {
            let size = (
                (LOGICAL_SIZE.0 * monitor.scale) as i32,
                (LOGICAL_SIZE.1 * monitor.scale) as i32,
            );
            let (x, y) = popup::popup_origin(monitor.cursor, size, monitor.work_area);
            self.ui.window().set_position(PhysicalPosition::new(x, y));
        }
        self.takes_focus.set(take_focus);
        self.ui.set_takes_focus(take_focus);
        if take_focus {
            // Abrir la ventana para escribir no viene de una selección: no hay nada que avisar.
            self.ui.set_notice(Notice::None);
        }

        if let Some(hwnd) = self.hwnd.get() {
            popup::set_no_activate(hwnd, !take_focus);
            popup::show(hwnd, take_focus);
            self.ui.window().request_redraw();
            return;
        }

        // Primera vez: Slint crea la ventana sin activarla (with_active(false) en main.rs). El HWND
        // existe recién en la siguiente vuelta del event loop.
        if let Err(error) = self.ui.show() {
            eprintln!("no se pudo mostrar la ventana: {error}");
            return;
        }
        let weak = Rc::downgrade(self);
        Timer::single_shot(Duration::ZERO, move || {
            with_view(&weak, |view| {
                let Some(hwnd) = super::read_hwnd(view.ui.window()) else {
                    eprintln!("Slint no entregó el HWND de la ventana");
                    return;
                };
                view.hwnd.set(Some(hwnd));
                popup::set_no_activate(hwnd, !take_focus);
                popup::show(hwnd, take_focus);
            });
        });
    }

    /// Abre la ventana sin foco con un texto que viene de fuera (la selección o el OCR) y su
    /// traducción. Sin texto, deja la entrada vacía y muestra `notice`.
    pub fn show_source(self: &Rc<Self>, text: Option<String>, notice: Notice) {
        match text {
            Some(text) => {
                self.ui.set_source_text(text.as_str().into());
                self.translate(text);
            }
            None => {
                self.cancel_translation();
                self.ui.set_source_text("".into());
                self.ui.set_result_text("".into());
                self.ui.set_notice(notice);
            }
        }
        self.show_at_cursor(false);
    }

    /// Lanza la traducción de `text`; cancela la que estuviera en curso. El resultado llega por
    /// partes y se va mostrando.
    fn translate(&self, text: String) {
        self.ui.set_result_text("".into());
        self.ui.set_error_text("".into());
        if text.trim().is_empty() {
            self.cancel_translation();
            self.ui.set_notice(Notice::None);
            return;
        }
        let Some(translator) = &self.translator else {
            self.ui.set_notice(Notice::NoProvider);
            return;
        };
        self.ui.set_notice(Notice::None);
        self.ui.set_translating(true);

        let ui = self.ui.as_weak();
        let current = self.current_request.clone();
        let chars = text.chars().count();
        let start = Instant::now();
        let first_delta = AtomicBool::new(true);
        let id = translator.translate(translation::request(text), move |update| {
            log_update(&update, start, chars, &first_delta);
            let current = current.clone();
            let _ = ui.upgrade_in_event_loop(move |ui| {
                if update.request == current.load(Ordering::Relaxed) {
                    apply(&ui, update.event);
                }
            });
        });
        // Los eventos se muestran en el hilo de la UI, que es este: ninguno se procesa antes de
        // guardar el id.
        self.current_request.store(id, Ordering::Relaxed);
    }

    /// Lee en voz alta la traducción o, si todavía no hay, el texto de entrada.
    fn speak(&self) {
        let result = self.ui.get_result_text();
        let text = if result.trim().is_empty() {
            self.ui.get_source_text()
        } else {
            result
        };
        if text.trim().is_empty() {
            return;
        }
        self.ui.set_status_text("".into());
        let ui = self.ui.as_weak();
        crate::speak::speak(text.to_string(), move |message| {
            let _ = ui.upgrade_in_event_loop(move |ui| ui.set_status_text(message.into()));
        });
    }

    fn cancel_translation(&self) {
        if let Some(translator) = &self.translator {
            translator.cancel();
        }
        self.ui.set_translating(false);
    }

    pub fn is_visible(&self) -> bool {
        self.hwnd.get().is_some_and(popup::is_visible)
    }

    /// Oculta la ventana y cancela la traducción en curso: nadie la va a leer y cuesta tokens.
    pub fn hide(&self) {
        self.cancel_translation();
        if let Some(hwnd) = self.hwnd.get() {
            popup::hide(hwnd);
        }
    }

    /// Prueba del foco para la prueba 1 del prototipo. Tras `delay` muestra la ventana sin foco, con
    /// foco y otra vez sin foco, ocultándola entre cada paso, e informa por consola qué ventana quedó
    /// activa. El tercer paso comprueba que mostrar de nuevo con Win32 sigue funcionando. Termina la app.
    pub fn run_focus_probe(self: &Rc<Self>, delay: Duration) {
        let view = self.clone();
        Timer::single_shot(delay, move || {
            probe_step(&view, false, "1. sin foco", |view| {
                probe_step(view, true, "2. con foco", |view| {
                    probe_step(view, false, "3. sin foco, al volver a mostrar", |_| {
                        let _ = slint::quit_event_loop();
                    });
                });
            });
        });
    }
}

/// Muestra la ventana, espera a que Windows asiente el foco, informa, la oculta y sigue con `next`.
fn probe_step(
    view: &Rc<MainWindowView>,
    take_focus: bool,
    label: &'static str,
    next: impl FnOnce(&Rc<MainWindowView>) + 'static,
) {
    let previous = popup::foreground_window().0;
    view.show_at_cursor(take_focus);
    let view = view.clone();
    Timer::single_shot(Duration::from_millis(700), move || {
        report(label, previous, &view);
        view.hide();
        let view = view.clone();
        Timer::single_shot(Duration::from_millis(500), move || next(&view));
    });
}

fn report(mode: &str, previous: isize, view: &MainWindowView) {
    // El título de la ventana activa no se imprime: puede revelar lo que el usuario está haciendo.
    let (hwnd, _title) = popup::foreground_window();
    let owner = if Some(hwnd) == view.hwnd.get() {
        "tikray"
    } else if hwnd == previous {
        "la app de origen"
    } else {
        "otra ventana"
    };
    println!("[{mode}] ventana activa: {owner}");
}

/// Muestra un evento del proveedor en la ventana.
fn apply(ui: &MainWindow, event: TranslateEvent) {
    match event {
        TranslateEvent::Started => ui.set_translating(true),
        TranslateEvent::Delta(delta) => {
            let mut text = ui.get_result_text().to_string();
            text.push_str(&delta);
            ui.set_result_text(text.into());
        }
        TranslateEvent::Done { text } => {
            ui.set_result_text(text.trim().into());
            ui.set_translating(false);
        }
        TranslateEvent::Failed(error) => {
            ui.set_result_text("".into());
            ui.set_error_text(error.to_string().into());
            ui.set_notice(Notice::TranslateFailed);
            ui.set_translating(false);
        }
    }
}

/// Informa tiempos y largos, nunca el texto: los logs no deben guardar lo que el usuario traduce.
fn log_update(update: &Update, start: Instant, chars: usize, first_delta: &AtomicBool) {
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    let provider = update.provider;
    match &update.event {
        TranslateEvent::Started => {}
        TranslateEvent::Delta(_) => {
            if first_delta.swap(false, Ordering::Relaxed) {
                eprintln!("[traducción] {provider}: primer fragmento a los {ms:.0} ms");
            }
        }
        TranslateEvent::Done { text } => eprintln!(
            "[traducción] {provider}: {chars} → {} caracteres en {ms:.0} ms",
            text.chars().count()
        ),
        TranslateEvent::Failed(error) => {
            eprintln!("[traducción] {provider}: falló a los {ms:.0} ms: {error}");
        }
    }
}

fn with_view(weak: &Weak<MainWindowView>, action: impl FnOnce(&Rc<MainWindowView>)) {
    if let Some(view) = weak.upgrade() {
        action(&view);
    }
}

/// Avisa a la ventana principal que la configuración cambió (idiomas, servicios, tema). La llama
/// la ventana de configuración después de guardar. Esqueleto: la completa la tarea A de H6.
pub fn config_changed() {}
