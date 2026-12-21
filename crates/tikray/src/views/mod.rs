pub mod about;
pub mod capture_overlay;
pub mod history;
pub mod langs;
pub mod main_window;
pub mod settings;

use std::time::Duration;

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::winit_030::winit::event::WindowEvent;
use slint::winit_030::winit::platform::windows::WindowExtWindows;
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{ComponentHandle, Global, Timer};
use tikray_platform_windows::theme::{set_caption_dark_mode, system_prefers_dark};
use tikray_storage::ThemeMode;

use crate::ui::Theme;

/// HWND de una ventana de Slint, como entero para tikray-platform-windows. Existe recién cuando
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

fn apply_content_theme<C: ComponentHandle>(ui: &C) -> bool
where
    for<'a> Theme<'a>: Global<'a, C>,
{
    let dark = is_dark();
    ui.global::<Theme>().set_dark(dark);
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

/// Deja a winit escuchar los cambios del sistema, incluso con un tema explícito: Windows
/// puede repintar la barra y hay que reafirmar la preferencia de la app.
fn watch_secondary_theme<C: ComponentHandle + 'static>(ui: &C)
where
    for<'a> Theme<'a>: Global<'a, C>,
{
    let weak = ui.as_weak();
    ui.window().on_winit_window_event(move |_, event| {
        if matches!(event, WindowEvent::ThemeChanged(_))
            && let Some(ui) = weak.upgrade()
        {
            refresh_secondary_theme(&ui);
        }
        EventResult::Propagate
    });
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
        center_on_cursor_monitor(window);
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
                    center_on_cursor_monitor(ui.window());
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

/// Centra una ventana en el monitor del cursor. Solo al abrirla: si ya está visible, el usuario
/// pudo moverla. Antes de mostrarla por primera vez Slint aún no conoce su tamaño (0x0); en ese
/// caso no hace nada y la vista vuelve a llamar después del primer `show`.
pub fn center_on_cursor_monitor(window: &slint::Window) {
    let size = window.size();
    if size.width == 0 || size.height == 0 {
        return;
    }
    let Some(monitor) = tikray_platform_windows::popup::cursor_monitor() else {
        return;
    };
    let size = (
        i32::try_from(size.width).unwrap_or(i32::MAX),
        i32::try_from(size.height).unwrap_or(i32::MAX),
    );
    let (x, y) = tikray_platform_windows::popup::centered_origin(size, monitor.work_area);
    window.set_position(slint::PhysicalPosition::new(x, y));
}
