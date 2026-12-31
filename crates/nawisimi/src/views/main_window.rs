//! Ventana principal: entrada de texto, idiomas y una tarjeta de resultado por servicio.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use super::langs::{lang_name, lang_position, langs_in_order};
use nawisimi_core::{Lang, Orchestrator, ProviderError, TranslateEvent, TranslateRequest, Update};
use nawisimi_platform_windows::clipboard;
use nawisimi_platform_windows::popup::{self, Rect};
use nawisimi_storage::ProviderAccount;
use slint::winit_030::{
    EventResult, WinitWindowAccessor,
    winit::event::{ElementState, WindowEvent},
};
use slint::{
    Color, ComponentHandle, Model, ModelRc, PhysicalPosition, PhysicalSize, SharedString, Timer,
    TimerMode, VecModel,
};

use super::{Fit, scale};
use crate::app::{self, BrokenProvider};
use crate::i18n::{self, tr, tr_args};
use crate::ui::{CardData, CardMenuRow, CardState};
use crate::{MainWindow, Notice, registry, views};

/// Primera entrada de la lista de origen: deja que la app detecte el idioma.
fn auto_label() -> String {
    tr("Detectar idioma")
}

/// Íconos del menú ⋯: los de `Icons` en theme.slint.
const RETRY_GLYPH: &str = "\u{E72C}";
const SETTINGS_GLYPH: &str = "\u{E713}";
const CHECK_GLYPH: &str = "\u{E73E}";

/// Largo máximo de la vista previa de una tarjeta colapsada (Slint recorta lo que no cabe).
const PREVIEW_CHARS: usize = 200;
/// Cuánto dura el ícono de «copiado».
const COPIED_FEEDBACK: Duration = Duration::from_millis(1500);
/// Cuánto espera una tarjeta sin recibir texto antes de avisar que el servicio tarda. No cancela:
/// un modelo de razonamiento puede pensar bastante antes de responder.
const SLOW_AFTER: Duration = Duration::from_secs(15);
/// Cada cuánto se busca un clic fuera de la ventana abierta sin foco.
const OUTSIDE_CLICK_POLL: Duration = Duration::from_millis(30);

thread_local! {
    // Los avisos que llegan de otros hilos (traducción, voz, copiado) y las funciones libres
    // (`config_changed`) alcanzan la vista desde el hilo de la UI, el único donde existe.
    static VIEW: RefCell<Weak<MainWindowView>> = const { RefCell::new(Weak::new()) };
}

/// Una traducción en curso para un servicio. La fila `i` del modelo de tarjetas es `runs[i]`.
struct CardRun {
    provider_id: &'static str,
    /// Distingue los eventos de un reintento de los del intento anterior del mismo servicio.
    run: u64,
    started: Instant,
    /// Lo que llegó por streaming hasta ahora.
    streamed: String,
    /// `None` mientras sigue en curso.
    outcome: Option<Result<String, String>>,
    /// Se cortó al ocultar la ventana (su `outcome` es el aviso de «cancelada»): no cuenta como un
    /// resultado para el historial.
    cancelled: bool,
}

impl CardRun {
    /// Sigue en curso y todavía no llegó nada de texto.
    fn is_waiting(&self) -> bool {
        self.outcome.is_none() && self.streamed.is_empty()
    }
}

#[derive(Clone, PartialEq, Eq)]
enum SpeakTarget {
    Input,
    Card(&'static str),
}

enum SpeakPhase {
    /// Sintetizando o descargando el audio.
    Synthesizing,
    /// El audio ya se entregó al reproductor; `heard` indica que se vio sonar.
    Playing { since: Instant, heard: bool },
}

struct Speaking {
    target: SpeakTarget,
    token: u64,
    phase: SpeakPhase,
}

#[derive(Clone, Copy)]
enum CopyTarget {
    Input,
    Card(&'static str),
}

#[derive(Default)]
struct State {
    /// Sube con cada traducción nueva y al cancelar: los eventos de otra generación se descartan.
    generation: u64,
    next_run: u64,
    request: Option<TranslateRequest>,
    runs: Vec<CardRun>,
    /// Ya se guardó en el historial.
    recorded: bool,
    /// Orquestador de la traducción en curso (para cancelarla) y los de los reintentos.
    main: Option<Arc<Orchestrator>>,
    retries: Vec<Arc<Orchestrator>>,
    /// Idioma de origen elegido; `None` es detectarlo.
    source: Option<Lang>,
    speaking: Option<Speaking>,
    speak_token: u64,
    /// Tarjeta del menú ⋯ abierto y qué hace cada una de sus filas.
    card_menu: Option<(usize, Vec<CardAction>)>,
}

/// Lo que hace una fila del menú ⋯ de una tarjeta.
#[derive(Clone, Debug, PartialEq, Eq)]
enum CardAction {
    Retry,
    Configure,
    /// Pasar el servicio a la cuenta con este id.
    UseAccount(String),
}

pub struct MainWindowView {
    ui: MainWindow,
    /// Se conoce después de que Slint crea la ventana nativa, en el primer `show`.
    hwnd: Cell<Option<isize>>,
    takes_focus: Cell<bool>,
    cards: Rc<VecModel<CardData>>,
    state: RefCell<State>,
    copied_timer: Timer,
    speak_timer: Timer,
    /// Corre solo mientras la ventana está visible sin foco.
    outside_click_timer: Timer,
    /// Tamaño en píxeles que `place_centered` le pidió a la ventana (ver `scale::FixedSize`).
    size_guard: scale::FixedSize,
}

/// Conecta un callback de la ventana con un método de la vista sin repetir el `Weak`.
macro_rules! bind {
    ($view:expr, $setter:ident, |$v:ident $(, $arg:ident)*| $body:expr) => {{
        let weak = Rc::downgrade($view);
        $view
            .ui
            .$setter(move |$($arg),*| with_view(&weak, |$v| $body));
    }};
}

impl MainWindowView {
    pub fn new() -> Result<Rc<Self>, slint::PlatformError> {
        let cards = Rc::new(VecModel::default());
        let view = Rc::new(Self {
            ui: MainWindow::new()?,
            hwnd: Cell::new(None),
            takes_focus: Cell::new(false),
            cards: cards.clone(),
            state: RefCell::new(State::default()),
            copied_timer: Timer::default(),
            speak_timer: Timer::default(),
            outside_click_timer: Timer::default(),
            size_guard: scale::FixedSize::default(),
        });
        VIEW.with(|cell| *cell.borrow_mut() = Rc::downgrade(&view));

        view.ui.set_cards(ModelRc::from(cards));

        bind!(&view, on_close_clicked, |v| v.hide());
        // La ventana principal se oculta antes de abrir otra, para que no queden solapadas.
        bind!(&view, on_history_clicked, |v| {
            v.hide();
            views::history::open();
        });
        bind!(&view, on_settings_clicked, |v| {
            v.hide();
            views::settings::open();
        });
        view.ui.set_needs_api_key(!registry::HAS_UNOFFICIAL);
        bind!(&view, on_configure_services_clicked, |v| {
            v.hide();
            views::settings::open_at_first_provider();
        });
        bind!(&view, on_shortcut_warning_clicked, |v| {
            v.hide();
            views::settings::open();
        });
        bind!(&view, on_translate_clicked, |v| v.translate());
        bind!(&view, on_source_edited, |v| v.refresh_languages());
        bind!(&view, on_clear_clicked, |v| v.clear());
        bind!(&view, on_swap_clicked, |v| v.swap_languages());
        bind!(&view, on_source_picked, |v, index| v.pick_source(index));
        bind!(&view, on_target_picked, |v, index| v.pick_target(index));
        bind!(&view, on_copy_input_clicked, |v| v.copy(CopyTarget::Input));
        bind!(&view, on_speak_input_clicked, |v| v
            .toggle_speak(SpeakTarget::Input));
        bind!(&view, on_card_speak_clicked, |v, index| v.card_speak(index));
        bind!(&view, on_card_copy_clicked, |v, index| v.card_copy(index));
        bind!(&view, on_card_retry_clicked, |v, index| v.retry(index));
        bind!(&view, on_card_configure_clicked, |v, index| v
            .configure(index));
        bind!(&view, on_card_menu_opening, |v, index| v
            .fill_card_menu(index));
        bind!(&view, on_card_menu_picked, |v, row| v.pick_card_menu(row));
        bind!(&view, on_window_height_changed, |v| if v.is_visible() {
            v.place_centered();
        });

        // Tamaño de la interfaz. La ventana se dimensiona y se coloca sola (`place_centered`), así
        // que aquí solo cambia su escala.
        views::watch_scale(&view.ui, Fit::SelfSized);

        // La ventana se comporta como un menú: se oculta al hacer clic en otra app, salvo que esté
        // fijada. Con foco avisa Windows (`Focused(false)`); sin foco, `watch_outside_clicks`.
        let weak = Rc::downgrade(&view);
        view.ui
            .window()
            .on_winit_window_event(move |window, event| {
                match event {
                    // Windows cambió la escala de la ventana (otro monitor, o la de la pantalla): Slint
                    // recibe esa escala por el porcentaje de la interfaz y winit dimensiona la
                    // ventana por su cuenta. Este aviso llega después de lo que haya pedido
                    // `place_centered` (winit lo guarda mientras el manejador está ocupado): el
                    // tamaño pedido ya no vale y se vuelve a fijar cuando winit termine.
                    WindowEvent::ScaleFactorChanged { .. } => {
                        let mut handled = false;
                        with_view(&weak, |view| {
                            view.size_guard.forget();
                            view.fix_size_after_scale_change();
                            handled =
                                views::handle_system_scale_change(&view.ui, event, Fit::SelfSized);
                        });
                        if handled {
                            return EventResult::PreventDefault;
                        }
                    }
                    // Slint pide a winit un tamaño lógico cuando recalcula las restricciones de la
                    // ventana y winit lo convierte con la escala de Windows sola: se vuelve a pedir el
                    // tamaño exacto en píxeles.
                    WindowEvent::Resized(_) => {
                        let mut handled = false;
                        with_view(&weak, |view| {
                            handled = view.size_guard.guard(window, event);
                        });
                        if handled {
                            return EventResult::PreventDefault;
                        }
                    }
                    WindowEvent::Focused(false) => with_view(&weak, |view| {
                        if view.takes_focus.get() && !view.ui.get_pinned() {
                            view.hide();
                        }
                    }),
                    // Abierta sin foco (Windows se lo negó), un clic dentro significa que el usuario
                    // quiere editar: la ventana toma el foco para que el teclado llegue a ella.
                    WindowEvent::MouseInput {
                        state: ElementState::Pressed,
                        ..
                    } => with_view(&weak, |view| {
                        if !view.takes_focus.get() {
                            view.take_focus_on_click();
                        }
                    }),
                    _ => {}
                }
                EventResult::Propagate
            });

        view.refresh_from_config();
        Ok(view)
    }

    /// Abre la ventana para escribir. No viene de una selección: no hay nada que avisar.
    pub fn open(self: &Rc<Self>) {
        self.ui.set_notice(Notice::None);
        self.show_centered(true);
    }

    /// Muestra la ventana centrada en el monitor del cursor. Con `take_focus == false`, la app de origen conserva el
    /// foco y su selección.
    fn show_centered(self: &Rc<Self>, take_focus: bool) {
        self.takes_focus.set(take_focus);
        // La escala va antes que todo: el alto de la ventana y su tamaño en píxeles dependen de
        // ella. Casi siempre ya está al día (no hace nada); la ventana nativa nace con la escala
        // de Windows sola.
        views::apply_scale(&self.ui, Fit::SelfSized);
        // Primero las tarjetas y los avisos: el alto de la ventana sale de ellos.
        self.refresh_from_config();
        self.place_centered();

        if let Some(hwnd) = self.hwnd.get() {
            self.reveal(hwnd, take_focus);
            self.ui.window().request_redraw();
            return;
        }

        // Primera vez: Slint crea la ventana sin activarla (with_active(false) en main.rs). El HWND
        // existe recién en la siguiente vuelta del event loop.
        if let Err(error) = self.ui.show() {
            tracing::error!("no se pudo mostrar la ventana principal: {error}");
            return;
        }
        let weak = Rc::downgrade(self);
        Timer::single_shot(Duration::ZERO, move || {
            with_view(&weak, |view| {
                let Some(hwnd) = super::read_hwnd(view.ui.window()) else {
                    tracing::error!("Slint no entregó el HWND de la ventana principal");
                    return;
                };
                view.hwnd.set(Some(hwnd));
                // La primera vez, Slint dimensionó la ventana a su manera (con las restricciones,
                // que convierte con la escala de Windows sola). Desde aquí, el tamaño exacto en
                // píxeles lo pone `place_centered`, antes de mostrarla.
                views::apply_scale(&view.ui, Fit::SelfSized);
                view.place_centered();
                view.reveal(hwnd, take_focus);
            });
        });
    }

    /// Muestra la ventana ya colocada. Si Windows no le da el foco, se comporta como una abierta sin
    /// foco: un clic fuera la oculta y uno dentro la activa.
    fn reveal(self: &Rc<Self>, hwnd: isize, take_focus: bool) {
        popup::set_no_activate(hwnd, !take_focus);
        let focused = popup::show(hwnd, take_focus);
        if take_focus {
            self.ui.invoke_focus_input();
            if !focused {
                tracing::warn!("Windows no le dio el foco a la ventana principal");
                self.takes_focus.set(false);
            }
        }
        self.watch_outside_clicks(hwnd);
    }

    /// Oculta la ventana abierta sin foco (Windows se lo negó) cuando se hace clic fuera de ella,
    /// salvo que esté fijada. Con foco no hace falta: lo resuelve `Focused(false)`.
    fn watch_outside_clicks(self: &Rc<Self>, hwnd: isize) {
        self.outside_click_timer.stop();
        if self.takes_focus.get() {
            return;
        }
        let mut clicks = popup::OutsideClicks::watch(hwnd);
        let weak = Rc::downgrade(self);
        self.outside_click_timer
            .start(TimerMode::Repeated, OUTSIDE_CLICK_POLL, move || {
                with_view(&weak, |view| {
                    if view.takes_focus.get() || !view.is_visible() {
                        view.outside_click_timer.stop();
                    } else if clicks.poll() && !view.ui.get_pinned() {
                        view.hide();
                        view.outside_click_timer.stop();
                    }
                });
            });
    }

    /// Pasa la ventana abierta sin foco a ventana con foco. Se difiere a la siguiente vuelta del
    /// event loop: cambiar el estilo y activar la ventana dentro del evento de winit generaría
    /// mensajes anidados. El clic acaba de llegar a este proceso, así que Windows permite
    /// `SetForegroundWindow`. Desde ahí se comporta como al abrirla con el atajo: un clic en
    /// otra app la oculta, salvo que esté fijada.
    fn take_focus_on_click(self: &Rc<Self>) {
        let Some(hwnd) = self.hwnd.get() else { return };
        self.takes_focus.set(true);
        self.outside_click_timer.stop();
        Timer::single_shot(Duration::ZERO, move || {
            popup::set_no_activate(hwnd, false);
            popup::show(hwnd, true);
        });
    }

    /// Abre la ventana con el texto seleccionado en otra app y su traducción, y el cursor en la
    /// entrada para corregirlo. Sin texto, deja la entrada vacía y muestra `notice`.
    pub fn show_source(self: &Rc<Self>, text: Option<String>, notice: Notice) {
        match text {
            Some(text) => {
                self.ui.set_source_text(text.into());
                self.refresh_languages();
                self.translate();
            }
            None => self.show_empty(notice),
        }
        self.ui.invoke_cursor_to_end();
        self.show_centered(true);
    }

    /// Igual que [`Self::show_source`], con un texto tomado del portapapeles (terminales).
    /// El aviso dice hace cuánto se copió, para que el usuario note si no era lo que quería.
    pub fn show_clipboard_source(self: &Rc<Self>, text: String, age: Duration) {
        self.ui.set_source_text(text.into());
        self.refresh_languages();
        self.translate();
        // `translate` limpia el aviso. «Sin servicios» importa más que de dónde salió el texto.
        if self.ui.get_notice() == Notice::None {
            self.ui
                .set_clipboard_age(i32::try_from(age.as_secs()).unwrap_or(i32::MAX));
            self.ui.set_notice(Notice::ClipboardText);
        }
        self.ui.invoke_cursor_to_end();
        self.show_centered(true);
    }

    /// Igual que [`Self::show_source`], con el texto del OCR. El aviso dice si el
    /// texto quedó en el portapapeles. Sin texto, deja la entrada vacía y muestra `notice`.
    pub fn show_recognized(
        self: &Rc<Self>,
        text: Option<String>,
        copied: bool,
        notice: Notice,
        used_fallback: bool,
    ) {
        match text {
            Some(text) => {
                self.ui.set_source_text(text.into());
                self.refresh_languages();
                self.translate();
                // `translate` limpia el aviso. Que la copia falló importa más que «sin servicios»;
                // que salió bien, menos. `used_fallback`: se eligió PaddleOCR y se usó el OCR de
                // Windows; el aviso lo dice sin dejar de confirmar la copia.
                if !copied {
                    self.ui.set_notice(Notice::OcrCopyFailed);
                } else if self.ui.get_notice() == Notice::None {
                    self.ui.set_notice(if used_fallback {
                        Notice::OcrCopiedFallback
                    } else {
                        Notice::OcrCopied
                    });
                }
            }
            None => self.show_empty(notice),
        }
        self.ui.invoke_cursor_to_end();
        self.show_centered(true);
    }

    fn show_empty(&self, notice: Notice) {
        self.stop_running(false);
        self.reset_cards();
        self.ui.set_source_text("".into());
        self.ui.set_status_text("".into());
        self.ui.set_notice(notice);
        self.refresh_languages();
    }

    /// Ajusta el alto de la ventana a las tarjetas y la centra en el área de trabajo del monitor del
    /// cursor. El alto lo calcula `main-window.slint`; aquí solo se le da el límite del monitor.
    fn place_centered(&self) {
        let Some(monitor) = popup::cursor_monitor() else {
            return;
        };
        // La escala de Slint es la del monitor por el tamaño de la interfaz (la misma que recibe la
        // ventana en `views::apply_scale`): con ella, el alto lógico por la escala son los píxeles
        // reales y el máximo lógico es lo que cabe en el monitor.
        let scale = scale::effective_scale(monitor.scale, scale::percent());
        self.ui
            .set_max_window_height(max_logical_height(monitor.work_area, scale));
        let size = self.pixel_size(scale);
        let (x, y) = popup::centered_origin(size, monitor.work_area);
        // Antes de pedir el tamaño: si la ventana cambia de monitor, winit cambia su tamaño por la
        // escala nueva. El aviso de ese cambio le llega a Slint más tarde, cuando este manejador
        // termina (ver `fix_size_after_scale_change`).
        self.ui.window().set_position(PhysicalPosition::new(x, y));
        // Slint aplica el nuevo alto en la siguiente vuelta del event loop; si la ventana ya existe,
        // se pide ahora para que no se vea un instante con el alto anterior.
        if self.hwnd.get().is_some() {
            // En físicos, con la escala del monitor del cursor: `LogicalSize` usaría la del monitor
            // donde estaba la ventana, y no coincidiría con el tamaño usado para centrarla.
            self.size_guard.set(
                self.ui.window(),
                PhysicalSize::new(
                    u32::try_from(size.0).unwrap_or(0),
                    u32::try_from(size.1).unwrap_or(0),
                ),
            );
        }
    }

    /// Tamaño de la ventana en píxeles con la escala `scale`: su tamaño lógico por la escala.
    fn pixel_size(&self, scale: f32) -> (i32, i32) {
        window_pixels(
            self.ui.get_window_width(),
            self.ui.get_window_height(),
            scale,
        )
    }

    /// Vuelve a fijar el tamaño en píxeles cuando winit termina de atender un cambio de escala de
    /// Windows. Si la ventana está oculta no hay nada que fijar: `place_centered` lo hará al
    /// mostrarla.
    fn fix_size_after_scale_change(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        Timer::single_shot(Duration::ZERO, move || {
            with_view(&weak, |view| {
                let window = view.ui.window();
                if !view.is_visible() {
                    return;
                }
                let Some(system) = scale::system_scale(window) else {
                    return;
                };
                let (width, height) =
                    view.pixel_size(scale::effective_scale(system, scale::percent()));
                view.size_guard.set(
                    window,
                    PhysicalSize::new(
                        u32::try_from(width).unwrap_or(0),
                        u32::try_from(height).unwrap_or(0),
                    ),
                );
            });
        });
    }

    /// Avisa que algún atajo no se pudo registrar; vacío lo quita.
    pub fn set_shortcut_warning(&self, text: &str) {
        self.ui.set_shortcut_warning(text.into());
    }

    pub fn is_visible(&self) -> bool {
        self.hwnd.get().is_some_and(popup::is_visible)
    }

    /// Oculta la ventana y cancela las traducciones en curso: nadie las va a leer y cuestan
    /// tokens. Las tarjetas cortadas quedan con «Reintentar».
    pub fn hide(&self) {
        self.stop_running(true);
        if let Some(hwnd) = self.hwnd.get() {
            popup::hide(hwnd);
        }
    }

    // --- Configuración -------------------------------------------------------------------

    /// Tema, fuente, idiomas y tarjetas según la configuración actual.
    fn refresh_from_config(&self) {
        views::apply_content_theme(&self.ui);
        self.refresh_language_lists();
        self.refresh_languages();
        self.sync_cards();
    }

    /// Las listas de idiomas de los menús, con los nombres y el orden del idioma de la interfaz.
    fn refresh_language_lists(&self) {
        let target_names: Vec<SharedString> = langs_in_order()
            .iter()
            .map(|lang| lang_name(*lang).into())
            .collect();
        let mut source_names = vec![SharedString::from(auto_label())];
        source_names.extend(target_names.iter().cloned());
        self.ui
            .set_source_langs(ModelRc::new(VecModel::from(source_names)));
        self.ui
            .set_target_langs(ModelRc::new(VecModel::from(target_names)));
    }

    /// Pone los idiomas de la cápsula de origen y de destino. El de origen se detecta mientras
    /// el usuario escribe, a menos que haya elegido uno.
    fn refresh_languages(&self) {
        let target = app::core().config().target_lang;
        let fixed = self.state.borrow().source;
        let detected = match fixed {
            Some(_) => None,
            None => detect_for_ui(&self.ui.get_source_text()),
        };
        let (label, source_index) = match (fixed, detected) {
            (Some(lang), _) => (lang_name(lang).to_owned(), lang_position(lang) + 1),
            (None, Some(lang)) => (lang_name(lang).to_owned(), 0),
            (None, None) => (auto_label(), 0),
        };
        self.ui.set_source_label(label.into());
        self.ui.set_source_detected(detected.is_some());
        self.ui
            .set_source_index(i32::try_from(source_index).unwrap_or(0));
        // Mismo criterio que `TranslateRequest::effective_target`: si el texto ya está en el
        // destino, se traduce al alternativo, y la cápsula debe decirlo.
        let alternate = app::core()
            .config()
            .alternate()
            .filter(|_| fixed.or(detected) == Some(target));
        self.ui
            .set_target_label(lang_name(alternate.unwrap_or(target)).into());
        self.ui.set_target_is_alternate(alternate.is_some());
        self.ui
            .set_target_index(i32::try_from(lang_position(target)).unwrap_or(0));
    }

    /// Ajusta las tarjetas a los servicios activos tras un cambio de configuración: si todavía no se
    /// tradujo nada o cambió la lista, se rehacen vacías; si no, solo se refrescan los servicios con error.
    fn sync_cards(&self) {
        let expected: Vec<&'static str> = app::core()
            .orchestrator()
            .providers()
            .iter()
            .map(|provider| provider.id())
            .collect();
        let same = {
            let state = self.state.borrow();
            // Sin traducción no hay resultados que conservar: las tarjetas vacías se rehacen.
            state.request.is_some()
                && state.runs.len() == expected.len()
                && state
                    .runs
                    .iter()
                    .zip(&expected)
                    .all(|(run, id)| run.provider_id == *id)
        };
        if !same {
            self.stop_running(false);
            self.reset_cards();
            return;
        }
        let kept = self.state.borrow().runs.len();
        while self.cards.row_count() > kept {
            self.cards.remove(self.cards.row_count() - 1);
        }
        for broken in app::core().broken_providers() {
            self.cards.push(broken_card(&broken));
        }
        // La lista de servicios con error pudo achicarse: el acordeón vuelve a la primera tarjeta
        // en vez de reabrir más tarde un índice viejo.
        self.ui.set_expanded_card(clamp_expanded(
            self.ui.get_expanded_card(),
            self.cards.row_count(),
        ));
        self.ui.set_menu(0);
    }

    /// Quita los resultados y deja una tarjeta vacía por servicio: los activos y los que no se
    /// pudieron crear.
    fn reset_cards(&self) {
        {
            let mut state = self.state.borrow_mut();
            state.runs.clear();
            state.request = None;
            state.recorded = false;
        }
        self.ui.set_expanded_card(0);
        self.ui.set_menu(0);
        let core = app::core();
        let mut rows: Vec<CardData> = core
            .orchestrator()
            .providers()
            .iter()
            .map(|provider| service_card(provider.id(), provider.display_name(), CardState::Idle))
            .collect();
        rows.extend(core.broken_providers().iter().map(broken_card));
        self.cards.set_vec(rows);
    }

    /// Con la ventana visible, los servicios activos pudieron cambiar el número de tarjetas: la
    /// ventana cambia de alto y se vuelve a centrar.
    fn on_config_changed(&self) {
        self.refresh_from_config();
        if self.is_visible() {
            self.place_centered();
        }
    }

    // --- Idiomas -------------------------------------------------------------------------

    fn pick_source(self: &Rc<Self>, index: i32) {
        // 0 es «Detectar idioma»; las demás entradas siguen el orden de `langs_in_order`.
        let lang = usize::try_from(index - 1)
            .ok()
            .and_then(|i| langs_in_order().get(i))
            .copied();
        self.state.borrow_mut().source = lang;
        self.refresh_languages();
        self.retranslate_if_translated();
    }

    fn pick_target(self: &Rc<Self>, index: i32) {
        let Some(lang) = usize::try_from(index)
            .ok()
            .and_then(|i| langs_in_order().get(i))
        else {
            return;
        };
        self.set_target(*lang);
    }

    fn set_target(self: &Rc<Self>, lang: Lang) {
        if let Err(error) = app::core().update_config(|config| config.target_lang = lang) {
            tracing::error!("no se pudo guardar el idioma de destino: {error:#}");
            self.ui
                .set_status_text(tr("No se pudo guardar el idioma de destino.").into());
        }
        self.refresh_languages();
        self.retranslate_if_translated();
    }

    /// Intercambia origen y destino. Si ya hay una traducción, pasa a ser el texto de entrada:
    /// así se traduce de vuelta. Sin traducción, solo cambia el destino al idioma detectado.
    fn swap_languages(self: &Rc<Self>) {
        let current = self
            .state
            .borrow()
            .source
            .or_else(|| detect_for_ui(&self.ui.get_source_text()));
        let Some(new_target) = current else {
            return;
        };
        let old_target = app::core().config().target_lang;
        let first_result = self.state.borrow().runs.iter().find_map(|run| {
            run.outcome
                .as_ref()
                .and_then(|outcome| outcome.as_ref().ok().cloned())
        });
        if let Some(result) = first_result {
            self.state.borrow_mut().source = Some(old_target);
            self.ui.set_source_text(result.into());
        } else {
            self.state.borrow_mut().source = None;
        }
        self.set_target(new_target);
    }

    fn retranslate_if_translated(self: &Rc<Self>) {
        let translated = self.state.borrow().request.is_some();
        if translated && !self.ui.get_source_text().trim().is_empty() {
            self.translate();
        }
    }

    // --- Traducción ----------------------------------------------------------------------

    fn build_request(&self, text: String) -> TranslateRequest {
        let config = app::core().config();
        let source = self
            .state
            .borrow()
            .source
            // La misma detección que las cápsulas: así el destino que muestran es el que se usa.
            .or_else(|| detect_for_ui(&text));
        TranslateRequest {
            text,
            source,
            target: config.target_lang,
            alternate: config.alternate(),
        }
    }

    /// Traduce la entrada con todos los servicios activos; cancela lo que estuviera en curso.
    /// Cada servicio llena su tarjeta a medida que llegan los fragmentos.
    fn translate(self: &Rc<Self>) {
        let text = self.ui.get_source_text().to_string();
        self.stop_running(false);
        self.ui.set_notice(Notice::None);
        self.ui.set_status_text("".into());
        if text.trim().is_empty() {
            self.reset_cards();
            return;
        }

        let core = app::core();
        let orchestrator = core.orchestrator();
        let broken = core.broken_providers();
        let request = self.build_request(text);
        let runs: Vec<CardRun> = orchestrator
            .providers()
            .iter()
            .map(|provider| CardRun {
                provider_id: provider.id(),
                run: 0,
                started: Instant::now(),
                streamed: String::new(),
                outcome: None,
                cancelled: false,
            })
            .collect();
        let mut rows: Vec<CardData> = orchestrator
            .providers()
            .iter()
            .map(|provider| {
                service_card(provider.id(), provider.display_name(), CardState::Streaming)
            })
            .collect();
        rows.extend(broken.iter().map(broken_card));

        if runs.is_empty() {
            {
                let mut state = self.state.borrow_mut();
                state.runs.clear();
                state.request = None;
            }
            self.cards.set_vec(rows);
            if broken.is_empty() {
                self.ui.set_notice(Notice::NoProvider);
            }
            return;
        }

        let generation = {
            let mut state = self.state.borrow_mut();
            state.runs = runs;
            state.request = Some(request.clone());
            state.recorded = false;
            state.main = Some(orchestrator.clone());
            state.generation
        };
        self.ui.set_expanded_card(0);
        self.ui.set_menu(0);
        self.cards.set_vec(rows);
        self.refresh_languages();
        self.watch_slow(generation, 0);
        orchestrator.translate(request, move |update| send_update(generation, 0, update));
    }

    /// Vuelve a traducir con un solo servicio, el de la tarjeta `index`.
    fn retry(self: &Rc<Self>, index: i32) {
        let Ok(index) = usize::try_from(index) else {
            return;
        };
        let (provider_id, request, generation) = {
            let state = self.state.borrow();
            let (Some(run), Some(request)) = (state.runs.get(index), state.request.clone()) else {
                return;
            };
            // Sin resultado todavía: la petición sigue viva y no hay forma de cortar solo esa.
            if run.outcome.is_none() {
                return;
            }
            (run.provider_id, request, state.generation)
        };
        let core = app::core();
        let Some(provider) = core
            .orchestrator()
            .providers()
            .iter()
            .find(|provider| provider.id() == provider_id)
            .cloned()
        else {
            return;
        };
        // Un orquestador de un solo servicio reutiliza todo el manejo de eventos y cancelación.
        let single = Arc::new(Orchestrator::new(core.runtime().clone(), vec![provider]));
        let run_id = {
            let mut state = self.state.borrow_mut();
            state.next_run += 1;
            let run_id = state.next_run;
            let run = &mut state.runs[index];
            run.run = run_id;
            run.started = Instant::now();
            run.streamed.clear();
            run.outcome = None;
            run.cancelled = false;
            state.retries.push(single.clone());
            run_id
        };
        self.update_row(index, |row| {
            // Pudo cambiar la cuenta en uso desde la traducción anterior.
            row.name = service_name(provider_id, row.name.as_str()).into();
            row.state = CardState::Streaming;
            row.slow = false;
            set_body(row, "");
            row.time = "".into();
        });
        self.watch_slow(generation, run_id);
        single.translate(request, move |update| {
            send_update(generation, run_id, update)
        });
    }

    /// Si pasa `SLOW_AFTER` sin que llegue texto, avisa en las tarjetas del intento `run`.
    fn watch_slow(self: &Rc<Self>, generation: u64, run: u64) {
        let weak = Rc::downgrade(self);
        Timer::single_shot(SLOW_AFTER, move || {
            with_view(&weak, |view| view.mark_slow(generation, run));
        });
    }

    fn mark_slow(&self, generation: u64, run: u64) {
        let waiting: Vec<(usize, &'static str)> = {
            let state = self.state.borrow();
            if state.generation != generation {
                return;
            }
            state
                .runs
                .iter()
                .enumerate()
                .filter(|(_, card)| card.run == run && card.is_waiting())
                .map(|(index, card)| (index, card.provider_id))
                .collect()
        };
        for (index, provider) in waiting {
            tracing::info!(
                provider,
                seconds = SLOW_AFTER.as_secs(),
                "el servicio aún no responde"
            );
            self.update_row(index, |row| row.slow = true);
        }
    }

    /// Aplica un evento de un servicio a su tarjeta. Descarta los de traducciones o intentos viejos.
    fn on_update(&self, generation: u64, run: u64, update: Update) {
        let Update {
            provider, event, ..
        } = update;
        let mut state = self.state.borrow_mut();
        if state.generation != generation {
            return;
        }
        let Some(index) = state
            .runs
            .iter()
            .position(|card| card.provider_id == provider && card.run == run)
        else {
            return;
        };
        let card = &mut state.runs[index];
        match event {
            TranslateEvent::Started => {}
            TranslateEvent::Delta(delta) => {
                card.streamed.push_str(&delta);
                let body = card.streamed.clone();
                drop(state);
                self.update_row(index, |row| {
                    row.slow = false;
                    set_body(row, &body);
                });
            }
            TranslateEvent::Done { text } => {
                let elapsed = card.started.elapsed();
                let text = text.trim().to_owned();
                // Solo tamaños y tiempos: los logs no guardan lo que el usuario traduce.
                tracing::info!(
                    provider,
                    chars = text.chars().count(),
                    ms = elapsed.as_millis(),
                    "traducción terminada"
                );
                card.outcome = Some(Ok(text.clone()));
                drop(state);
                self.update_row(index, |row| {
                    row.state = CardState::Done;
                    row.slow = false;
                    set_body(row, &text);
                    row.time = format_seconds(elapsed).into();
                });
                self.record_if_finished();
            }
            TranslateEvent::Failed(error) => {
                tracing::warn!(
                    provider,
                    kind = app::error_kind(&error),
                    status = app::error_status(&error),
                    ms = card.started.elapsed().as_millis(),
                    "traducción fallida"
                );
                let message = friendly_error(provider, &error);
                card.outcome = Some(Err(message.clone()));
                drop(state);
                self.update_row(index, |row| {
                    row.state = CardState::Failed;
                    row.slow = false;
                    set_body(row, &message);
                    row.time = "".into();
                });
                self.record_if_finished();
            }
        }
    }

    /// Guarda en el historial cuando todas las tarjetas de la traducción terminaron. Un reintento
    /// posterior no vuelve a guardar.
    fn record_if_finished(&self) {
        let (request, results) = {
            let mut state = self.state.borrow_mut();
            if state.recorded || state.runs.iter().any(|run| run.outcome.is_none()) {
                return;
            }
            let Some(request) = state.request.clone() else {
                return;
            };
            // Las tarjetas cortadas por `hide()` y no reintentadas no son un resultado.
            let results: Vec<(String, Result<String, String>)> = state
                .runs
                .iter()
                .filter(|run| !run.cancelled)
                .filter_map(|run| {
                    run.outcome
                        .clone()
                        .map(|outcome| (run.provider_id.to_owned(), outcome))
                })
                .collect();
            if results.is_empty() {
                return;
            }
            state.recorded = true;
            (request, results)
        };
        app::core().record_history(
            request.text.clone(),
            request.source,
            request.effective_target(),
            results,
        );
    }

    /// Cancela lo que esté traduciendo. Con `mark_cancelled`, las tarjetas sin terminar quedan
    /// como falladas («cancelada») y la traducción no se guarda en el historial.
    fn stop_running(&self, mark_cancelled: bool) {
        let (main, retries, unfinished) = {
            let mut state = self.state.borrow_mut();
            state.generation += 1;
            let unfinished: Vec<usize> = state
                .runs
                .iter()
                .enumerate()
                .filter(|(_, run)| run.outcome.is_none())
                .map(|(index, _)| index)
                .collect();
            for &index in &unfinished {
                let run = &state.runs[index];
                tracing::info!(
                    provider = run.provider_id,
                    chars = run.streamed.chars().count(),
                    ms = run.started.elapsed().as_millis(),
                    "traducción cancelada"
                );
            }
            if mark_cancelled && !unfinished.is_empty() {
                // `recorded` queda como está: una traducción cortada no se guardó, y si el usuario
                // reintenta las tarjetas cortadas, `record_if_finished` la guardará entonces.
                for &index in &unfinished {
                    state.runs[index].outcome = Some(Err(tr("Traducción cancelada.")));
                    state.runs[index].cancelled = true;
                }
            }
            (
                state.main.take(),
                std::mem::take(&mut state.retries),
                unfinished,
            )
        };
        if let Some(main) = main {
            main.cancel();
        }
        for retry in retries {
            retry.cancel();
        }
        if mark_cancelled {
            let message = tr("Traducción cancelada.");
            for index in unfinished {
                self.update_row(index, |row| {
                    row.state = CardState::Failed;
                    row.slow = false;
                    set_body(row, &message);
                    row.time = "".into();
                });
            }
        }
    }

    /// Vacía la entrada y los resultados.
    fn clear(self: &Rc<Self>) {
        self.stop_running(false);
        self.reset_cards();
        self.ui.set_source_text("".into());
        self.ui.set_notice(Notice::None);
        self.ui.set_status_text("".into());
        self.refresh_languages();
    }

    fn update_row(&self, index: usize, change: impl FnOnce(&mut CardData)) {
        if let Some(mut row) = self.cards.row_data(index) {
            change(&mut row);
            self.cards.set_row_data(index, row);
        }
    }

    /// Abre la configuración en la sección del servicio de la tarjeta `index`.
    fn configure(&self, index: i32) {
        let Some(row) = usize::try_from(index)
            .ok()
            .and_then(|index| self.cards.row_data(index))
        else {
            return;
        };
        self.hide();
        views::settings::open_at_provider(row.id.as_str());
    }

    // --- Menú ⋯ de una tarjeta ------------------------------------------------------------

    fn fill_card_menu(&self, index: i32) {
        let Ok(index) = usize::try_from(index) else {
            return;
        };
        let Some(card) = self.cards.row_data(index) else {
            return;
        };
        let config = app::core().config();
        let (rows, actions) = card_menu(
            card.state,
            config.accounts(card.id.as_str()),
            config.storage_id(card.id.as_str()),
        );
        self.state.borrow_mut().card_menu = Some((index, actions));
        self.ui.set_card_menu(ModelRc::new(VecModel::from(rows)));
    }

    fn pick_card_menu(self: &Rc<Self>, row: i32) {
        let menu = self.state.borrow_mut().card_menu.take();
        let Some((index, actions)) = menu else {
            return;
        };
        let action = usize::try_from(row).ok().and_then(|row| actions.get(row));
        let card = i32::try_from(index).unwrap_or(-1);
        match action {
            Some(CardAction::Retry) => self.retry(card),
            Some(CardAction::Configure) => self.configure(card),
            Some(CardAction::UseAccount(account_id)) => self.use_account(index, account_id),
            None => {}
        }
    }

    /// Pasa el servicio de la tarjeta a otra cuenta y repite con ella lo que ya se había traducido.
    fn use_account(self: &Rc<Self>, index: usize, account_id: &str) {
        let Some(card) = self.cards.row_data(index) else {
            return;
        };
        let core = app::core();
        if core.config().storage_id(card.id.as_str()) == account_id {
            return;
        }
        if let Err(error) = core.activate_account(card.id.as_str(), account_id) {
            tracing::error!("no se pudo cambiar de cuenta: {error:#}");
            self.ui
                .set_status_text(tr("No se pudo cambiar de cuenta.").into());
            return;
        }
        views::settings::accounts_changed();
        let (was_translated, is_finished) = {
            let state = self.state.borrow();
            let run = state.runs.get(index);
            (
                state.request.is_some(),
                run.is_some_and(|run| run.outcome.is_some()),
            )
        };
        // Rehace las tarjetas si la cuenta nueva no se pudo crear, o si la anterior no se podía.
        self.on_config_changed();
        let kept_cards = self.state.borrow().request.is_some();
        if kept_cards && is_finished {
            // Solo esta tarjeta: los demás servicios no gastan otra petición.
            self.retry(i32::try_from(index).unwrap_or(-1));
        } else if was_translated && !self.ui.get_source_text().trim().is_empty() {
            // La petición en curso usa la cuenta anterior y no se puede cortar sola.
            self.translate();
        }
    }

    // --- Copiar ---------------------------------------------------------------------------

    fn card_copy(self: &Rc<Self>, index: i32) {
        let Some(id) = self.card_provider(index) else {
            return;
        };
        self.copy(CopyTarget::Card(id));
    }

    fn card_provider(&self, index: i32) -> Option<&'static str> {
        let index = usize::try_from(index).ok()?;
        self.state
            .borrow()
            .runs
            .get(index)
            .map(|run| run.provider_id)
    }

    fn copy(self: &Rc<Self>, target: CopyTarget) {
        let text = match target {
            CopyTarget::Input => self.ui.get_source_text().to_string(),
            CopyTarget::Card(id) => self.card_text(id),
        };
        if text.trim().is_empty() {
            return;
        }
        // Escribir en el portapapeles puede esperar a otra app: no se hace en el hilo de la UI.
        thread::spawn(move || {
            let result = clipboard::write_text(&text).map_err(|error| error.message());
            let _ = slint::invoke_from_event_loop(move || {
                with_current(|view| view.copied(target, result));
            });
        });
    }

    /// Traducción de un servicio: la terminada o, si sigue en curso, lo recibido hasta ahora.
    fn card_text(&self, id: &str) -> String {
        let state = self.state.borrow();
        let Some(run) = state.runs.iter().find(|run| run.provider_id == id) else {
            return String::new();
        };
        match &run.outcome {
            Some(Ok(text)) => text.clone(),
            Some(Err(_)) => String::new(),
            None => run.streamed.clone(),
        }
    }

    fn copied(self: &Rc<Self>, target: CopyTarget, result: Result<(), String>) {
        if let Err(message) = result {
            tracing::warn!("no se pudo copiar al portapapeles: {message}");
            self.ui
                .set_status_text(tr("No se pudo copiar al portapapeles.").into());
            return;
        }
        match target {
            CopyTarget::Input => self.ui.set_input_copied(true),
            CopyTarget::Card(id) => self.mark_card(id, |row| row.copied = true),
        }
        let weak = Rc::downgrade(self);
        self.copied_timer
            .start(TimerMode::SingleShot, COPIED_FEEDBACK, move || {
                with_view(&weak, |view| {
                    view.ui.set_input_copied(false);
                    for index in 0..view.cards.row_count() {
                        view.update_row(index, |row| row.copied = false);
                    }
                });
            });
    }

    fn mark_card(&self, id: &str, change: impl FnOnce(&mut CardData)) {
        let index = self
            .state
            .borrow()
            .runs
            .iter()
            .position(|run| run.provider_id == id);
        if let Some(index) = index {
            self.update_row(index, change);
        }
    }

    // --- Leer en voz alta ----------------------------------------------------------------

    fn card_speak(self: &Rc<Self>, index: i32) {
        if let Some(id) = self.card_provider(index) {
            self.toggle_speak(SpeakTarget::Card(id));
        }
    }

    /// Lee el texto en voz alta; si ya se está leyendo ese mismo, lo detiene.
    fn toggle_speak(self: &Rc<Self>, target: SpeakTarget) {
        let core = app::core();
        let already = self
            .state
            .borrow()
            .speaking
            .as_ref()
            .is_some_and(|speaking| speaking.target == target);
        if already {
            core.stop_speaking();
            self.finish_speaking();
            return;
        }
        let (text, lang) = match target {
            SpeakTarget::Input => {
                let text = self.ui.get_source_text().to_string();
                let lang = self.state.borrow().source.or_else(|| detect_for_ui(&text));
                (text, lang)
            }
            SpeakTarget::Card(id) => {
                let lang = self
                    .state
                    .borrow()
                    .request
                    .as_ref()
                    .map(TranslateRequest::effective_target);
                (self.card_text(id), lang)
            }
        };
        if text.trim().is_empty() {
            return;
        }
        let token = {
            let mut state = self.state.borrow_mut();
            state.speak_token += 1;
            let token = state.speak_token;
            state.speaking = Some(Speaking {
                target,
                token,
                phase: SpeakPhase::Synthesizing,
            });
            token
        };
        self.ui.set_status_text("".into());
        self.sync_speaking();
        let weak = Rc::downgrade(self);
        self.speak_timer
            .start(TimerMode::Repeated, Duration::from_millis(200), move || {
                with_view(&weak, |view| view.tick_speaking());
            });
        core.speak(text, lang, move |result| {
            let _ = slint::invoke_from_event_loop(move || {
                with_current(|view| view.speech_ready(token, result));
            });
        });
    }

    /// Llega cuando la voz se sintetizó y se entregó al reproductor, o falló.
    fn speech_ready(&self, token: u64, result: Result<(), String>) {
        let current = self
            .state
            .borrow()
            .speaking
            .as_ref()
            .is_some_and(|speaking| speaking.token == token);
        if !current {
            // Ya no es la lectura vigente. El núcleo descarta las obsoletas antes de reproducirlas
            // (`AppCore::speak`), así que aquí no hay nada que cortar.
            return;
        }
        match result {
            Ok(()) => {
                if let Some(speaking) = self.state.borrow_mut().speaking.as_mut() {
                    speaking.phase = SpeakPhase::Playing {
                        since: Instant::now(),
                        heard: false,
                    };
                }
            }
            Err(message) => {
                self.finish_speaking();
                // `message` es el texto para el usuario y puede traer datos del servicio: el motivo
                // (solo su categoría) ya lo registró `AppCore::speak`.
                tracing::debug!("la lectura en voz alta terminó con error");
                self.ui.set_status_text(message.into());
            }
        }
    }

    /// Detecta cuándo termina de sonar para devolver el ícono de «leer».
    fn tick_speaking(&self) {
        let finished = {
            let mut state = self.state.borrow_mut();
            match state.speaking.as_mut() {
                None => true,
                Some(Speaking {
                    phase: SpeakPhase::Playing { since, heard },
                    ..
                }) => {
                    if app::core().audio().is_playing() {
                        *heard = true;
                        false
                    } else {
                        // Si nunca se oyó sonar, se espera un poco: el reproductor tarda en arrancar.
                        *heard || since.elapsed() > Duration::from_secs(4)
                    }
                }
                Some(_) => false,
            }
        };
        if finished {
            self.finish_speaking();
        }
    }

    fn finish_speaking(&self) {
        self.state.borrow_mut().speaking = None;
        self.speak_timer.stop();
        self.sync_speaking();
    }

    /// Refleja en la interfaz qué se está leyendo.
    fn sync_speaking(&self) {
        let target = self
            .state
            .borrow()
            .speaking
            .as_ref()
            .map(|speaking| speaking.target.clone());
        self.ui
            .set_input_speaking(target == Some(SpeakTarget::Input));
        let ids: Vec<&'static str> = self
            .state
            .borrow()
            .runs
            .iter()
            .map(|run| run.provider_id)
            .collect();
        for (index, id) in ids.into_iter().enumerate() {
            let speaking = target == Some(SpeakTarget::Card(id));
            self.update_row(index, |row| row.speaking = speaking);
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
    view.show_centered(take_focus);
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
        "nawisimi"
    } else if hwnd == previous {
        "la app de origen"
    } else {
        "otra ventana"
    };
    tracing::info!(mode, owner, "ventana activa");
}

/// Pasa un evento de un servicio (que llega en un hilo de tokio) al hilo de la UI.
fn send_update(generation: u64, run: u64, update: Update) {
    let _ = slint::invoke_from_event_loop(move || {
        with_current(|view| view.on_update(generation, run, update));
    });
}

fn with_view(weak: &Weak<MainWindowView>, action: impl FnOnce(&Rc<MainWindowView>)) {
    if let Some(view) = weak.upgrade() {
        action(&view);
    }
}

/// Ejecuta `action` con la ventana principal, si existe. Solo en el hilo de la UI.
fn with_current(action: impl FnOnce(&Rc<MainWindowView>)) {
    if let Some(view) = VIEW.with(|cell| cell.borrow().upgrade()) {
        action(&view);
    }
}

/// Cambió el tamaño de la interfaz: si la ventana principal está abierta, se vuelve a dimensionar y
/// centrar ya, con la escala nueva. La llama `views::scale_changed`. Hilo de la UI.
pub(super) fn scale_changed() {
    with_current(|view| {
        if view.is_visible() {
            view.place_centered();
        }
    });
}

/// Avisa a la ventana principal que la configuración cambió (idiomas, servicios, tema). La llama
/// la ventana de configuración después de guardar. Se puede llamar desde cualquier hilo.
pub fn config_changed() {
    let _ = slint::invoke_from_event_loop(|| with_current(|view| view.on_config_changed()));
}

// --- Datos de las tarjetas ------------------------------------------------------------------

/// Tarjeta de un servicio activo, sin texto todavía.
fn service_card(id: &'static str, fallback_name: &str, state: CardState) -> CardData {
    let name = service_name(id, fallback_name);
    let (badge, color) = badge_for(id, &name);
    CardData {
        id: id.into(),
        name: name.into(),
        badge: badge.into(),
        badge_color: color,
        state,
        ..CardData::default()
    }
}

/// Nombre de la tarjeta de un servicio: el de la cuenta en uso, si tiene cuentas.
fn service_name(id: &str, fallback_name: &str) -> String {
    match app::core().config().active_account(id) {
        Some(account) => account.name.clone(),
        None => registry::find_translate(id)
            .map_or(fallback_name, |descriptor| descriptor.display_name)
            .to_owned(),
    }
}

/// Filas del menú ⋯ de una tarjeta y lo que hace cada una. Las cuentas solo se ofrecen si hay otra
/// a la que cambiar.
fn card_menu(
    state: CardState,
    accounts: &[ProviderAccount],
    active: &str,
) -> (Vec<CardMenuRow>, Vec<CardAction>) {
    let action = |text: String, glyph: &str| CardMenuRow {
        text: text.into(),
        glyph: glyph.into(),
        ..CardMenuRow::default()
    };
    let mut rows = Vec::new();
    let mut actions = Vec::new();
    // Mientras la tarjeta traduce, la petición en curso seguiría viva; sin traducción no hay nada
    // que repetir.
    if matches!(state, CardState::Done | CardState::Failed) {
        rows.push(action(tr("Reintentar"), RETRY_GLYPH));
        actions.push(CardAction::Retry);
    }
    rows.push(action(tr("Configurar"), SETTINGS_GLYPH));
    actions.push(CardAction::Configure);
    if accounts.len() > 1 {
        for account in accounts {
            let selected = account.id == active;
            rows.push(CardMenuRow {
                text: account.name.as_str().into(),
                glyph: if selected { CHECK_GLYPH } else { "" }.into(),
                selected,
                selectable: true,
            });
            actions.push(CardAction::UseAccount(account.id.clone()));
        }
    }
    (rows, actions)
}

/// Tamaño en píxeles de una ventana de `width` × `height` píxeles lógicos con la escala `scale`.
fn window_pixels(width: f32, height: f32, scale: f32) -> (i32, i32) {
    (
        (width * scale).round() as i32,
        (height * scale).round() as i32,
    )
}

/// Alto máximo de la ventana en píxeles lógicos: el área de trabajo del monitor (sin la barra de
/// tareas), que está en píxeles físicos.
fn max_logical_height(work_area: Rect, scale: f32) -> f32 {
    work_area.height() as f32 / scale.max(f32::EPSILON)
}

/// Tarjeta abierta del acordeón tras cambiar el número de tarjetas: si el índice ya no existe,
/// vuelve a la primera.
fn clamp_expanded(index: i32, rows: usize) -> i32 {
    match usize::try_from(index) {
        Ok(i) if i < rows => index,
        _ => 0,
    }
}

/// Pone el texto de una tarjeta y su vista previa de una línea (la que se ve colapsada).
fn set_body(row: &mut CardData, text: &str) {
    row.body = text.into();
    row.preview = preview_of(text).into();
}

/// Primeras palabras del texto en una sola línea: el salto de línea rompería la fila colapsada.
/// Slint recorta con «…» lo que no cabe; aquí solo se acota el largo.
fn preview_of(text: &str) -> String {
    // Perezoso: se llama en cada fragmento del streaming y solo hacen falta los primeros.
    let mut preview = String::new();
    let mut chars = 0;
    for word in text.split_whitespace() {
        if chars >= PREVIEW_CHARS {
            break;
        }
        if !preview.is_empty() {
            preview.push(' ');
            chars += 1;
        }
        for ch in word.chars().take(PREVIEW_CHARS.saturating_sub(chars)) {
            preview.push(ch);
            chars += 1;
        }
    }
    preview.trim_end().to_owned()
}

fn broken_card(broken: &BrokenProvider) -> CardData {
    let (badge, color) = badge_for(&broken.id, &broken.display_name);
    let message = friendly_error(&broken.id, &broken.error);
    CardData {
        id: broken.id.as_str().into(),
        name: broken.display_name.as_str().into(),
        badge: badge.into(),
        badge_color: color,
        state: CardState::Broken,
        preview: preview_of(&message).into(),
        body: message.into(),
        can_switch: app::core().config().accounts(&broken.id).len() > 1,
        ..CardData::default()
    }
}

/// Letra o sigla y color de la insignia de un servicio. Los conocidos usan el de su marca; el
/// resto, un gris neutro con su inicial.
fn badge_for(id: &str, name: &str) -> (String, Color) {
    let rgb = |r, g, b| Color::from_rgb_u8(r, g, b);
    match id {
        "google-web" => ("G".into(), rgb(0x42, 0x85, 0xf4)),
        "microsoft-edge" => ("M".into(), rgb(0x00, 0x78, 0xd4)),
        "deepl" => ("D".into(), rgb(0x1d, 0x4f, 0x91)),
        "openai-compat" => ("AI".into(), rgb(0x10, 0xa3, 0x7f)),
        _ => {
            let initial = name
                .chars()
                .next()
                .map_or_else(|| "?".to_owned(), |c| c.to_uppercase().to_string());
            (initial, rgb(0x6b, 0x72, 0x80))
        }
    }
}

/// Idioma del texto, para las cápsulas y para la petición (deben coincidir). Con una muestra del
/// principio basta y evita analizar textos enormes en cada tecla.
fn detect_for_ui(text: &str) -> Option<Lang> {
    let sample: String = text.chars().take(1000).collect();
    nawisimi_core::detect::detect(&sample)
}

/// «0,6 s» en español y «0.6 s» en inglés.
fn format_seconds(elapsed: Duration) -> String {
    format!(
        "{} s",
        i18n::localize_decimal(&format!("{:.1}", elapsed.as_secs_f64()))
    )
}

/// Mensaje para la tarjeta: dice qué hacer, sin detalles técnicos que el usuario no pueda usar.
fn friendly_error(provider: &str, error: &ProviderError) -> String {
    match error {
        ProviderError::Api { status, message } if is_unavailable(*status, message) => {
            // Solo este servicio deja elegir el modelo.
            let text = if provider == registry::ACCOUNTS_SERVICE.id {
                tr_args(
                    "El modelo no está disponible en este momento (error {}). Prueba de nuevo o elige otro en la configuración del servicio.",
                    &[status],
                )
            } else {
                tr_args(
                    "El servicio no está disponible en este momento (error {}). Prueba de nuevo en unos minutos.",
                    &[status],
                )
            };
            with_reason(text, message)
        }
        ProviderError::Api {
            status: status @ 402,
            message,
        } if provider == registry::ACCOUNTS_SERVICE.id => with_reason(
            tr_args(
                "Falta saldo para usar este modelo (error {}). Elige uno gratuito o recarga tu cuenta en el proveedor.",
                &[status],
            ),
            message,
        ),
        ProviderError::Network(_) => {
            tr("No hay conexión con el servicio. Revisa tu red o el proxy.")
        }
        ProviderError::Auth => {
            tr("El servicio rechazó la API key. Revísala en la configuración del servicio.")
        }
        ProviderError::RateLimited => {
            tr("Se alcanzó el límite de uso del servicio. Prueba de nuevo en unos minutos.")
        }
        ProviderError::Config(detail) => {
            let detail = i18n::provider_detail(detail.trim().trim_end_matches('.'));
            tr_args(
                "{}. Complétalo en la configuración del servicio.",
                &[&i18n::capitalize(&detail)],
            )
        }
        ProviderError::Api { status, message } => tr_args(
            "El servicio respondió {}: {}",
            &[status, &i18n::provider_detail(message)],
        ),
        other => i18n::error_text(other),
    }
}

/// El servicio, o el servidor que hay detrás de él, está caído o saturado. «Provider returned error»
/// es el aviso genérico de OpenRouter cuando falla el servidor del modelo, a veces con un 404; con
/// un 400 el problema es la petición. Los demás errores conservan su mensaje porque puede ser útil
/// (Ollama explica en un 500 que falta memoria).
fn is_unavailable(status: u16, message: &str) -> bool {
    matches!(status, 502..=504) || (status != 400 && message.trim() == GENERIC_REASON)
}

const GENERIC_REASON: &str = "Provider returned error";

/// Agrega a `text` el motivo que dio el servicio, tal como lo escribió, si dice algo útil: no el
/// aviso genérico de OpenRouter ni un cuerpo sin mensaje (la página HTML de un proxy, un JSON).
fn with_reason(text: String, reason: &str) -> String {
    let reason = reason.trim();
    if reason.is_empty() || reason == GENERIC_REASON || reason.starts_with(['<', '{', '[']) {
        return text;
    }
    format!("{text}\n{}", tr_args("Motivo: {}", &[&reason]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_joins_lines_and_is_capped() {
        assert_eq!(preview_of("  Hola\n\nmundo  "), "Hola mundo");
        let long = "palabra ".repeat(100);
        let preview = preview_of(&long);
        assert!(preview.chars().count() <= PREVIEW_CHARS);
        assert!(preview.starts_with("palabra palabra"));
        assert!(!preview.ends_with(' '));
    }

    #[test]
    fn expanded_card_falls_back_to_the_first() {
        assert_eq!(clamp_expanded(2, 3), 2);
        assert_eq!(clamp_expanded(3, 3), 0);
        assert_eq!(clamp_expanded(1, 0), 0);
        assert_eq!(clamp_expanded(-1, 3), 0);
    }

    #[test]
    fn max_height_is_the_work_area_in_logical_pixels() {
        let work = Rect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        assert_eq!(max_logical_height(work, 1.0), 1040.0);
        assert_eq!(max_logical_height(work, 1.25), 832.0);
        assert_eq!(max_logical_height(work, 2.0), 520.0);
    }

    #[test]
    fn the_height_limit_uses_the_scale_of_the_window_with_the_interface_size() {
        // Con 100 % de tamaño la escala es la de Windows: nada cambia.
        let work = Rect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        assert_eq!(
            max_logical_height(work, scale::effective_scale(1.25, 100)),
            832.0
        );
        // Con 125 % de tamaño a 1,25: escala 1,5625 y 1040 / 1,5625 = 665,6.
        let limit = max_logical_height(work, scale::effective_scale(1.25, 125));
        assert!((limit - 665.6).abs() < 0.01, "{limit}");
        // Y la ventana de ese alto lógico, ya en píxeles, no pasa del área de trabajo.
        assert!((limit * 1.5625).round() <= 1040.0);
    }

    #[test]
    fn the_window_size_in_pixels_is_its_logical_size_times_the_scale() {
        // 125 % de Windows por 115 %: 460 × 1,4375 = 661,25, que se redondea a 661.
        assert_eq!(window_pixels(460.0, 300.0, 1.4375), (661, 431));
        assert_eq!(window_pixels(460.0, 300.0, 1.25), (575, 375));
        assert_eq!(
            window_pixels(460.0, 300.0, scale::effective_scale(1.0, 150)),
            (690, 450)
        );
    }

    #[test]
    fn seconds_use_a_decimal_comma() {
        assert_eq!(format_seconds(Duration::from_millis(640)), "0,6 s");
        assert_eq!(format_seconds(Duration::from_millis(12_340)), "12,3 s");
    }

    #[test]
    fn errors_tell_the_user_what_to_do() {
        let network = friendly_error(
            "deepl",
            &ProviderError::Network("https://x?q=secreto".into()),
        );
        assert!(network.contains("red") && !network.contains("secreto"));
        let config = friendly_error("deepl", &ProviderError::Config("falta la API key".into()));
        assert_eq!(
            config,
            "Falta la API key. Complétalo en la configuración del servicio."
        );
        assert!(friendly_error("deepl", &ProviderError::Auth).contains("API key"));
    }

    #[test]
    fn unavailable_and_unpaid_models_show_the_reason_given_by_the_service() {
        let show = |provider: &str, status, message: &str| {
            let message = message.to_owned();
            friendly_error(provider, &ProviderError::Api { status, message })
        };
        let down = show(
            "openai-compat",
            502,
            "Free models are unavailable right now",
        );
        assert!(down.starts_with("El modelo no está disponible"), "{down}");
        assert!(
            down.ends_with("\nMotivo: Free models are unavailable right now"),
            "{down}"
        );

        let unpaid = show("openai-compat", 402, "Model calls need prepaid credit.");
        assert!(unpaid.starts_with("Falta saldo"), "{unpaid}");
        assert!(
            unpaid.ends_with("\nMotivo: Model calls need prepaid credit."),
            "{unpaid}"
        );

        // Sin un motivo legible queda solo el aviso.
        for message in [
            "",
            "Provider returned error",
            "<html>Bad Gateway</html>",
            "{\"a\":1}",
        ] {
            for status in [402, 502] {
                let text = show("openai-compat", status, message);
                assert!(!text.contains("Motivo"), "{text}");
            }
        }
        // DeepL no tiene modelos que elegir.
        assert!(!show("deepl", 402, "x").contains("modelo"));
    }

    #[test]
    fn an_unavailable_model_says_so_and_other_errors_keep_their_detail() {
        let show = |provider: &str, status, message: &str| {
            friendly_error(
                provider,
                &ProviderError::Api {
                    status,
                    message: message.into(),
                },
            )
        };
        for status in [404, 500, 503] {
            let text = show("openai-compat", status, "Provider returned error");
            assert!(text.starts_with("El modelo no está disponible"), "{text}");
            assert!(text.contains(&status.to_string()), "{text}");
        }
        assert!(show("deepl", 503, "busy").starts_with("El servicio no está disponible"));
        // La petición o la configuración están mal: el detalle es lo que ayuda.
        for (status, detail) in [
            (400, "Provider returned error"),
            (404, "No endpoints found for x"),
            (500, "model requires more system memory"),
        ] {
            let text = show("openai-compat", status, detail);
            assert!(text.contains(detail), "{text}");
        }
    }

    #[test]
    fn a_card_waits_only_until_the_first_text_or_the_end() {
        let mut run = CardRun {
            provider_id: "openai-compat",
            run: 0,
            started: Instant::now(),
            streamed: String::new(),
            outcome: None,
            cancelled: false,
        };
        assert!(run.is_waiting());
        run.streamed.push('a');
        assert!(!run.is_waiting());
        run.streamed.clear();
        run.outcome = Some(Err("falló".into()));
        assert!(!run.is_waiting());
    }

    #[test]
    fn texts_follow_the_interface_language() {
        i18n::with_lang(i18n::UiLang::English, || {
            assert_eq!(format_seconds(Duration::from_millis(640)), "0.6 s");
            let config = friendly_error("deepl", &ProviderError::Config("falta la API key".into()));
            assert_eq!(
                config,
                "The API key is missing. Complete it in the service settings."
            );
            let api = friendly_error(
                "deepl",
                &ProviderError::Api {
                    status: 400,
                    message: "busy".into(),
                },
            );
            assert_eq!(api, "The service responded with 400: busy");
            assert!(
                friendly_error("deepl", &ProviderError::Auth).starts_with("The service rejected")
            );
            assert_eq!(auto_label(), "Detect language");
        });
    }

    #[test]
    fn unknown_services_get_their_initial() {
        assert_eq!(badge_for("otro", "Yandex").0, "Y");
        assert_eq!(badge_for("openai-compat", "GPT").0, "AI");
    }

    #[test]
    fn the_card_menu_offers_accounts_only_when_there_is_another_one() {
        let account = |id: &str, name: &str| ProviderAccount {
            id: id.into(),
            name: name.into(),
            template: None,
        };
        let accounts = [account("a", "Uno"), account("a-2", "Dos")];
        let actions = |state, accounts: &[ProviderAccount]| card_menu(state, accounts, "a-2").1;
        assert_eq!(actions(CardState::Idle, &[]), [CardAction::Configure]);
        assert_eq!(
            actions(CardState::Done, &accounts[..1]),
            [CardAction::Retry, CardAction::Configure]
        );
        // Sin conexión con el servicio también se puede cambiar de cuenta.
        let (rows, actions) = card_menu(CardState::Broken, &accounts, "a-2");
        assert_eq!(
            actions,
            [
                CardAction::Configure,
                CardAction::UseAccount("a".into()),
                CardAction::UseAccount("a-2".into())
            ]
        );
        let shown: Vec<(&str, bool)> = rows
            .iter()
            .map(|row| (row.text.as_str(), row.selected))
            .collect();
        assert_eq!(
            shown,
            [("Configurar", false), ("Uno", false), ("Dos", true)]
        );
    }
}
