use std::cell::Cell;
use std::rc::{Rc, Weak};
use std::time::Duration;

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent};
use slint::{ComponentHandle, PhysicalPosition, Timer};
use tikray_platform_windows::popup;

use crate::MainWindow;

/// Tamaño de la ventana en píxeles lógicos; debe coincidir con `main-window.slint`.
const LOGICAL_SIZE: (f32, f32) = (420.0, 260.0);

pub struct MainWindowView {
    ui: MainWindow,
    /// Se conoce después de que Slint crea la ventana nativa, en el primer `show`.
    hwnd: Cell<Option<isize>>,
    takes_focus: Cell<bool>,
}

impl MainWindowView {
    pub fn new() -> Result<Rc<Self>, slint::PlatformError> {
        let view = Rc::new(Self {
            ui: MainWindow::new()?,
            hwnd: Cell::new(None),
            takes_focus: Cell::new(false),
        });

        let weak = Rc::downgrade(&view);
        view.ui
            .on_close_clicked(move || with_view(&weak, |view| view.hide()));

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
            self.ui.set_selection_missing(false);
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
                let Some(hwnd) = view.read_hwnd() else {
                    eprintln!("Slint no entregó el HWND de la ventana");
                    return;
                };
                view.hwnd.set(Some(hwnd));
                popup::set_no_activate(hwnd, !take_focus);
                popup::show(hwnd, take_focus);
            });
        });
    }

    /// Abre la ventana sin foco con el texto seleccionado en la app de origen y su traducción. Sin
    /// selección, deja la entrada vacía y lo avisa.
    pub fn show_selection(self: &Rc<Self>, text: Option<String>) {
        self.ui.set_selection_missing(text.is_none());
        let text = text.unwrap_or_default();
        // Eco en lugar de la traducción: la prueba 5 conecta el primer proveedor.
        self.ui.set_result_text(text.as_str().into());
        self.ui.set_source_text(text.into());
        self.show_at_cursor(false);
    }

    pub fn hide(&self) {
        if let Some(hwnd) = self.hwnd.get() {
            popup::hide(hwnd);
        }
    }

    fn read_hwnd(&self) -> Option<isize> {
        let handle = self.ui.window().window_handle();
        match handle.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(win32) => Some(win32.hwnd.get()),
            _ => None,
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
    let (hwnd, title) = popup::foreground_window();
    let owner = if Some(hwnd) == view.hwnd.get() {
        "tikray"
    } else if hwnd == previous {
        "la app de origen"
    } else {
        "otra ventana"
    };
    println!("[{mode}] ventana activa: {owner} ({title:?})");
}

fn with_view(weak: &Weak<MainWindowView>, action: impl FnOnce(&Rc<MainWindowView>)) {
    if let Some(view) = weak.upgrade() {
        action(&view);
    }
}
