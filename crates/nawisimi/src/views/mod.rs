pub mod about;
pub mod capture_overlay;
pub mod history;
pub mod langs;
pub mod main_window;
pub mod scale;
pub mod settings;

use std::cell::RefCell;
use std::time::Duration;

use nawisimi_platform_windows::popup;
use nawisimi_platform_windows::theme::{set_caption_dark_mode, system_prefers_dark};
use nawisimi_storage::ThemeMode;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::winit_030::winit::event::WindowEvent;
use slint::winit_030::winit::platform::windows::WindowExtWindows;
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{ComponentHandle, Global, PhysicalPosition, PhysicalSize, Timer};

use crate::ui::Theme;

thread_local! {
    // Las ventanas a las que se aplica el tamaño de la interfaz: todas menos la capa del OCR, que
    // cubre el monitor exacto (ver `capture_overlay`). Cada entrada la pone al día y devuelve
    // `false` cuando la ventana ya no existe. Solo se toca desde el hilo de la UI.
    static SCALED_WINDOWS: RefCell<Vec<Box<dyn Fn() -> bool>>> = const { RefCell::new(Vec::new()) };
}

/// HWND de una ventana de Slint, como entero para nawisimi-platform-windows. Existe recién cuando
/// Slint creó la ventana nativa (después del primer `show`).
pub fn read_hwnd(window: &slint::Window) -> Option<isize> {
    let handle = window.window_handle();
    match handle.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(win32) => Some(win32.hwnd.get()),
        _ => None,
    }
}

/// Resuelve el tema de la interfaz según la configuración.
pub fn is_dark() -> bool {
    match crate::app::core().config().theme {
        ThemeMode::System => system_prefers_dark(),
        ThemeMode::Light => false,
        ThemeMode::Dark => true,
    }
}

/// Pone en una ventana el tema, la fuente y el tamaño del texto de la configuración. Devuelve si el
/// tema es oscuro.
fn apply_content_theme<C: ComponentHandle>(ui: &C) -> bool
where
    for<'a> Theme<'a>: Global<'a, C>,
{
    let dark = is_dark();
    let config = crate::app::core().config();
    let theme = ui.global::<Theme>();
    theme.set_dark(dark);
    theme.set_custom_font(config.font_family.as_deref().unwrap_or_default().into());
    theme.set_reading_size(config.text_size as f32);
    dark
}

fn apply_caption_theme(window: &slint::Window, dark: bool) {
    if let Some(hwnd) = read_hwnd(window)
        && let Err(error) = set_caption_dark_mode(hwnd, dark)
    {
        tracing::warn!("no se pudo actualizar el tema de la barra de título: {error}");
    }
}

/// Actualiza el contenido y la barra de título de una ventana secundaria visible.
fn refresh_secondary_theme<C: ComponentHandle>(ui: &C)
where
    for<'a> Theme<'a>: Global<'a, C>,
{
    if ui.window().is_visible() {
        let dark = apply_content_theme(ui);
        apply_caption_theme(ui.window(), dark);
    }
}

/// Prepara una ventana secundaria (configuración, historial, «Acerca de»): deja a winit escuchar
/// los cambios del sistema, incluso con un tema explícito (Windows puede repintar la barra y hay
/// que reafirmar la preferencia de la app), y le aplica el tamaño de la interfaz.
fn setup_secondary_window<C: ComponentHandle + 'static>(ui: &C)
where
    for<'a> Theme<'a>: Global<'a, C>,
{
    let weak = ui.as_weak();
    ui.window().on_winit_window_event(move |_, event| {
        match event {
            WindowEvent::ScaleFactorChanged { .. } => {
                if let Some(ui) = weak.upgrade()
                    && handle_system_scale_change(&ui, event, Fit::WorkArea(Monitor::Window))
                {
                    return EventResult::PreventDefault;
                }
            }
            WindowEvent::ThemeChanged(_) => {
                if let Some(ui) = weak.upgrade() {
                    refresh_secondary_theme(&ui);
                }
            }
            _ => {}
        }
        EventResult::Propagate
    });
    watch_scale(ui, Fit::WorkArea(Monitor::Window));
}

/// Centra al abrir y aplica la barra nativa antes de activar una ventana secundaria.
/// El backend crea las ventanas sin activarlas ni ponerlas en la barra de tareas.
fn show_and_focus<C: ComponentHandle + 'static>(ui: &C) -> Result<(), slint::PlatformError>
where
    for<'a> Theme<'a>: Global<'a, C>,
{
    let window = ui.window();
    let was_visible = window.is_visible();
    let dark = apply_content_theme(ui);
    if !was_visible {
        // Si la ventana nativa ya existe (se abrió antes), la escala ya está al día y esto no hace
        // nada; la primera vez la alinea la vuelta siguiente del bucle.
        let resized = apply_scale(ui, Fit::WorkArea(Monitor::Cursor));
        center_on_cursor_monitor(window, resized);
    }
    ui.show()?;
    let focused = focus_secondary_window(window, dark);
    if !was_visible || !focused {
        // El tamaño y la ventana nativa pueden no estar listos hasta la primera vuelta del bucle.
        let weak = ui.as_weak();
        Timer::single_shot(Duration::ZERO, move || {
            if let Some(ui) = weak.upgrade()
                && ui.window().is_visible()
            {
                if !was_visible {
                    // La ventana nativa nace con la escala de Windows sola: aquí se le suma el
                    // porcentaje, y el centrado cuenta con el tamaño que va a tener.
                    let resized = apply_scale(&ui, Fit::WorkArea(Monitor::Cursor));
                    center_on_cursor_monitor(ui.window(), resized);
                }
                if !focused {
                    focus_secondary_window(ui.window(), is_dark());
                }
            }
        });
    }
    Ok(())
}

fn focus_secondary_window(window: &slint::Window, dark: bool) -> bool {
    window
        .with_winit_window(|native| {
            apply_caption_theme(window, dark);
            native.set_skip_taskbar(false);
            native.set_minimized(false);
            native.focus_window();
        })
        .is_some()
}

/// Cambió el idioma de la interfaz: vuelve a escribir los textos que arma Rust en las ventanas
/// abiertas (los de Slint se actualizan solos). La ventana de configuración se encarga de los
/// suyos y la principal se pone al día con `main_window::config_changed`, que quien guarda ya
/// llama. Hilo de la UI.
pub fn language_changed() {
    history::refresh_language();
    crate::hotkeys::refresh_warning();
}

// --- Tamaño de la interfaz --------------------------------------------------------------------

/// De qué monitor sale el área de trabajo a la que se ajusta una ventana.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Monitor {
    /// El que contiene la ventana: para una ventana que ya está abierta.
    Window,
    /// El del cursor: para una ventana que se está abriendo, que se va a centrar allí.
    Cursor,
}

/// Qué hacer con el tamaño de una ventana cuando cambia su escala.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    /// Conserva el tamaño lógico, sin pasar del área de trabajo del monitor. Si la ventana está
    /// abierta, también la mueve lo justo para que no se salga de él.
    WorkArea(Monitor),
    /// No toca el tamaño: la ventana se dimensiona y se coloca sola (la principal, en
    /// `MainWindowView::place_centered`).
    SelfSized,
}

/// Pone la ventana bajo el tamaño de la interfaz: la alinea ahora, si su ventana nativa ya existe,
/// y la vuelve a alinear en cada [`scale_changed`]. La capa del OCR no se registra: debe cubrir el
/// monitor exacto, con la escala de Windows sola.
pub fn watch_scale<C: ComponentHandle + 'static>(ui: &C, fit: Fit)
where
    for<'a> Theme<'a>: Global<'a, C>,
{
    let weak = ui.as_weak();
    SCALED_WINDOWS.with(|list| {
        list.borrow_mut()
            .push(Box::new(move || match weak.upgrade() {
                Some(ui) => {
                    apply_scale(&ui, fit);
                    true
                }
                None => false,
            }));
    });
    apply_scale(ui, fit);
}

/// Cambió el tamaño de la interfaz (ya con `scale::set_percent`): las ventanas existentes toman la
/// escala nueva y cambian de tamaño en esa proporción; las que se abran después nacen con ella. La
/// ventana principal también se recoloca, en el acto: así su tamaño en píxeles queda fijado antes de
/// que Slint recalcule las restricciones con la escala nueva. Hilo de la UI.
pub fn scale_changed() {
    SCALED_WINDOWS.with(|list| list.borrow_mut().retain(|apply| apply()));
    main_window::scale_changed();
}

/// Alinea la escala de la ventana con `escala de Windows × porcentaje` (ver [`scale::apply`]) y
/// devuelve su tamaño físico nuevo, si lo cambió.
pub fn apply_scale<C: ComponentHandle>(ui: &C, fit: Fit) -> Option<PhysicalSize>
where
    for<'a> Theme<'a>: Global<'a, C>,
{
    let window = ui.window();
    let applied = match fit {
        Fit::WorkArea(monitor) => scale::apply(
            window,
            Some(&|size, size_scale| fit_to_work_area(window, monitor, size, size_scale)),
        )?,
        Fit::SelfSized => scale::apply(window, None)?,
    };
    if let Fit::WorkArea(monitor) = fit {
        refresh_size_limits(ui);
        // Una ventana que se está abriendo se centra después; solo la ya abierta se mueve.
        if monitor == Monitor::Window
            && let Some(size) = applied.size
            && window.is_visible()
        {
            keep_inside_work_area(window, size);
        }
    }
    applied.size
}

/// Una ventana de la que winit avisa que cambió la escala de Windows (pasó a otro monitor o el
/// usuario cambió la de la pantalla): le entrega a Slint esa escala por el porcentaje. Devuelve
/// `true` si el evento era ese aviso; el filtro debe responder entonces `PreventDefault`.
fn handle_system_scale_change<C: ComponentHandle + 'static>(
    ui: &C,
    event: &WindowEvent,
    fit: Fit,
) -> bool
where
    for<'a> Theme<'a>: Global<'a, C>,
{
    if !scale::handle_system_change(ui.window(), event) {
        return false;
    }
    if matches!(fit, Fit::WorkArea(_)) {
        // Winit cambia el tamaño de la ventana al terminar este evento, y los límites de tamaño
        // siguen siendo los del monitor anterior. Con la ventana ya en su tamaño se recalculan (no
        // se puede dentro del evento: winit está a mitad de cambiar la ventana).
        let weak = ui.as_weak();
        Timer::single_shot(Duration::ZERO, move || {
            if let Some(ui) = weak.upgrade() {
                refresh_size_limits(&ui);
            }
        });
    }
    true
}

/// Obliga a Slint a volver a calcular los límites de tamaño de la ventana nativa con la escala
/// actual: alterna `Theme.constraints-refresh` (ver theme.slint), que cada ventana suma a su ancho
/// preferido. Esos límites solo cuentan cuando el usuario arrastra los bordes (Windows no los aplica
/// a los cambios de tamaño que pide el programa), pero sin esto quedarían con los píxeles de la
/// escala anterior. No sirve en la ventana principal, que tiene el mismo mínimo y máximo.
fn refresh_size_limits<C: ComponentHandle>(ui: &C)
where
    for<'a> Theme<'a>: Global<'a, C>,
{
    let theme = ui.global::<Theme>();
    let next = if theme.get_constraints_refresh() == 0.0 {
        0.001
    } else {
        0.0
    };
    theme.set_constraints_refresh(next);
}

/// Lo que el marco de la ventana (barra de título y bordes) suma a su tamaño interior, en píxeles.
fn frame_extra(window: &slint::Window) -> (u32, u32) {
    window
        .with_winit_window(|native| {
            let (outer, inner) = (native.outer_size(), native.inner_size());
            (
                outer.width.saturating_sub(inner.width),
                outer.height.saturating_sub(inner.height),
            )
        })
        .unwrap_or_default()
}

/// El monitor de referencia de `window`: el del cursor o el que la contiene.
fn monitor_area(window: &slint::Window, monitor: Monitor) -> Option<popup::MonitorArea> {
    match monitor {
        Monitor::Cursor => popup::cursor_monitor().map(|monitor| monitor.area()),
        Monitor::Window => read_hwnd(window).and_then(popup::window_monitor),
    }
}

/// Recorta `size` (interior, expresado con la escala `size_scale`) para que la ventana con su
/// marco no pase del área de trabajo del monitor: con un tamaño de interfaz grande en una pantalla
/// chica, una ventana más grande que la pantalla dejaría sus botones inalcanzables. Si el monitor
/// tiene otra escala que la de la ventana (se está abriendo en otro monitor), la comparación se
/// hace en los píxeles que la ventana tendrá allí.
fn fit_to_work_area(
    window: &slint::Window,
    monitor: Monitor,
    size: PhysicalSize,
    size_scale: f32,
) -> PhysicalSize {
    let Some(area) = monitor_area(window, monitor) else {
        return size;
    };
    let work = area.work_area;
    let (frame_width, frame_height) = frame_extra(window);
    let pixels = |length: i32| u32::try_from(length).unwrap_or(0);
    scale::fit_for_monitor(
        size,
        size_scale,
        scale::effective_scale(area.scale, scale::percent()),
        (
            pixels(work.width()).saturating_sub(frame_width),
            pixels(work.height()).saturating_sub(frame_height),
        ),
    )
}

/// Si el tamaño nuevo saca la ventana del área de trabajo de su monitor, la mueve lo justo para
/// que quepa. Una ventana que sigue cabiendo no se toca: el usuario pudo haberla puesto donde
/// quería.
fn keep_inside_work_area(window: &slint::Window, size: PhysicalSize) {
    let Some(area) = monitor_area(window, Monitor::Window) else {
        return;
    };
    let work = area.work_area;
    let (frame_width, frame_height) = frame_extra(window);
    let position = window.position();
    let (x, y) = scale::keep_inside(
        (position.x, position.y),
        (
            size.width.saturating_add(frame_width),
            size.height.saturating_add(frame_height),
        ),
        (work.left, work.top, work.right, work.bottom),
    );
    if (x, y) != (position.x, position.y) {
        window.set_position(PhysicalPosition::new(x, y));
    }
}

/// Centra una ventana en el monitor del cursor. Solo al abrirla: si ya está visible, el usuario
/// pudo moverla. Antes de mostrarla por primera vez Slint aún no conoce su tamaño (0x0); en ese
/// caso no hace nada y la vista vuelve a llamar después del primer `show`. `new_size` es el tamaño
/// que la ventana acaba de recibir de `apply_scale`: Slint lo registra recién cuando winit avisa
/// el cambio, así que `window.size()` todavía diría el anterior. Se centra con el tamaño que la
/// ventana tendrá en ese monitor (su tamaño lógico por la escala del monitor), no con el que tiene
/// en el monitor donde está ahora.
pub fn center_on_cursor_monitor(window: &slint::Window, new_size: Option<PhysicalSize>) {
    let size = new_size.unwrap_or_else(|| window.size());
    if size.width == 0 || size.height == 0 {
        return;
    }
    let Some(monitor) = popup::cursor_monitor() else {
        return;
    };
    let size = scale::resized_for_scale(
        size,
        window.scale_factor(),
        scale::effective_scale(monitor.scale, scale::percent()),
    );
    let size = (
        i32::try_from(size.width).unwrap_or(i32::MAX),
        i32::try_from(size.height).unwrap_or(i32::MAX),
    );
    let (x, y) = popup::centered_origin(size, monitor.work_area);
    window.set_position(PhysicalPosition::new(x, y));
}
