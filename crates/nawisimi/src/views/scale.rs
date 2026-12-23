//! Tamaño de la interfaz (decisión 0010): la escala de cada ventana es la de Windows para su
//! monitor multiplicada por el porcentaje de Configuración › General.
//!
//! Slint pasa de píxeles lógicos a físicos con un solo factor por ventana. El backend winit lo lee
//! de Windows al crear la ventana nativa y cada vez que ésta cambia de monitor o el usuario cambia
//! la escala de la pantalla. Aquí se le entrega `escala de Windows × porcentaje` con
//! `Window::dispatch_event`, así que el texto, los controles y las ventanas crecen juntos y el
//! ajuste por monitor se conserva (la parte de Windows sigue saliendo de cada monitor).
//!
//! Lo que el backend no hace por sí solo, y esto cubre:
//! - Al crear la ventana, winit entrega la escala de Windows sin el porcentaje: [`apply`] la corrige
//!   y agranda la ventana en la misma proporción.
//! - Slint convierte los tamaños **lógicos** que le pide a winit con la escala de Windows sola, no
//!   con la suya. Pasa al recalcular las restricciones de tamaño de la ventana (cuando cambia su
//!   alto, por ejemplo) y deja una ventana de tamaño fijo con un tamaño equivocado. [`FixedSize`]
//!   lo detecta y vuelve a pedir el tamaño exacto en píxeles.

use std::cell::Cell;
use std::sync::atomic::{AtomicU32, Ordering};

use nawisimi_storage::{DEFAULT_UI_SCALE, UI_SCALES};
use slint::winit_030::WinitWindowAccessor;
use slint::winit_030::winit::dpi::PhysicalSize as NativeSize;
use slint::winit_030::winit::event::WindowEvent;
use slint::{PhysicalSize, Window};

/// Diferencia mínima entre dos escalas para tratarlas como distintas (evita reaplicar por el
/// redondeo de un `f32`).
const SCALE_EPSILON: f32 = 0.001;

/// Porcentaje vigente. Lo escribe el hilo de la UI (al arrancar y al guardar la configuración).
static PERCENT: AtomicU32 = AtomicU32::new(DEFAULT_UI_SCALE);

/// Porcentaje del tamaño de la interfaz, uno de [`UI_SCALES`].
pub fn percent() -> u32 {
    PERCENT.load(Ordering::Relaxed)
}

/// Cambia el porcentaje. Un valor que no está en [`UI_SCALES`] vuelve al de por defecto.
pub fn set_percent(percent: u32) {
    let valid = if UI_SCALES.contains(&percent) {
        percent
    } else {
        DEFAULT_UI_SCALE
    };
    PERCENT.store(valid, Ordering::Relaxed);
}

/// Escala que se le da a Slint: la de Windows para el monitor (1,25 a 120 ppp) por el porcentaje.
pub fn effective_scale(system_scale: f32, percent: u32) -> f32 {
    system_scale * percent as f32 / 100.0
}

/// Tamaño físico que conserva el tamaño lógico cuando la escala pasa de `from` a `to`.
pub fn resized_for_scale(size: PhysicalSize, from: f32, to: f32) -> PhysicalSize {
    if from <= 0.0 || to <= 0.0 {
        return size;
    }
    let convert =
        |pixels: u32| (f64::from(pixels) / f64::from(from) * f64::from(to)).round() as u32;
    PhysicalSize::new(convert(size.width), convert(size.height))
}

/// Recorta `size` para que no pase de `available` (el área de trabajo del monitor, en píxeles).
pub fn fit_inside(size: PhysicalSize, available: (u32, u32)) -> PhysicalSize {
    PhysicalSize::new(size.width.min(available.0), size.height.min(available.1))
}

/// Recorta `size`, expresado con la escala `size_scale`, para que quepa en `available` píxeles de
/// un monitor cuya escala efectiva es `monitor_scale`. La comparación se hace en los píxeles que la
/// ventana tendrá en ese monitor, que puede tener otra escala que el monitor donde está ahora; el
/// resultado vuelve a la escala `size_scale`. Un tamaño que ya cabe se devuelve tal cual.
pub fn fit_for_monitor(
    size: PhysicalSize,
    size_scale: f32,
    monitor_scale: f32,
    available: (u32, u32),
) -> PhysicalSize {
    let in_monitor = resized_for_scale(size, size_scale, monitor_scale);
    let fitted = fit_inside(in_monitor, available);
    if fitted == in_monitor {
        size
    } else {
        resized_for_scale(fitted, monitor_scale, size_scale)
    }
}

/// Esquina superior izquierda más cercana a `origin` con la que una ventana de `size` cabe en el
/// área de trabajo `work` (izquierda, arriba, derecha, abajo). Si no cabe, gana el borde superior
/// izquierdo, como en `popup::centered_origin`.
pub fn keep_inside(origin: (i32, i32), size: (u32, u32), work: (i32, i32, i32, i32)) -> (i32, i32) {
    let (left, top, right, bottom) = work;
    let width = i32::try_from(size.0).unwrap_or(i32::MAX);
    let height = i32::try_from(size.1).unwrap_or(i32::MAX);
    let x = origin.0.min(right.saturating_sub(width)).max(left);
    let y = origin.1.min(bottom.saturating_sub(height)).max(top);
    (x, y)
}

/// Escala de Windows del monitor donde está la ventana. `None` mientras Slint no ha creado la
/// ventana nativa (ocurre en la primera vuelta del bucle de eventos tras crear o mostrar).
pub fn system_scale(window: &Window) -> Option<f32> {
    window.with_winit_window(|native| native.scale_factor() as f32)
}

/// Atiende el cambio de escala de Windows que winit avisa a una ventana (pasó a otro monitor o el
/// usuario cambió la escala de la pantalla): le da a Slint la escala con el porcentaje en vez de la
/// de Windows sola. Devuelve `true` si `event` era ese aviso; el filtro de eventos de la ventana
/// debe responder entonces `PreventDefault`, para que Slint no lo lea otra vez y pise la escala.
/// El cambio de tamaño de la ventana lo hace winit y llega a Slint como un `Resized`.
pub fn handle_system_change(window: &Window, event: &WindowEvent) -> bool {
    let WindowEvent::ScaleFactorChanged { scale_factor, .. } = event else {
        return false;
    };
    set_scale(window, effective_scale(*scale_factor as f32, percent()));
    true
}

/// Lo que cambió en una ventana al alinear su escala con [`apply`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Applied {
    /// Tamaño físico que se pidió para conservar el tamaño lógico de la ventana. `None` si no se
    /// le cambió el tamaño: se pidió que no, todavía no tenía uno (nunca se mostró; su primer
    /// `show` ya la dimensiona con la escala nueva) o está maximizada.
    pub size: Option<PhysicalSize>,
}

/// Alinea la escala de `window` con `escala de Windows × porcentaje`. Con `fit`, además agranda o
/// achica la ventana en esa proporción para conservar su tamaño lógico. `fit` recibe el tamaño
/// nuevo y la escala en que está expresado, y puede recortarlo (por ejemplo, al monitor). Sin
/// `fit`, el tamaño lo pone quien llama. Devuelve `None` si no hay ventana nativa todavía o si la
/// escala ya era la correcta.
///
/// Una ventana maximizada o a pantalla completa conserva su tamaño: pedirle uno le quitaría ese
/// estado. Solo cambia la escala, y Slint se entera de su tamaño lógico nuevo.
///
/// Hay que llamarla después de crear la ventana nativa y cada vez que cambia el porcentaje. Hilo de
/// la UI.
pub fn apply(
    window: &Window,
    fit: Option<&dyn Fn(PhysicalSize, f32) -> PhysicalSize>,
) -> Option<Applied> {
    let target = effective_scale(system_scale(window)?, percent());
    let current = window.scale_factor();
    if (current - target).abs() < SCALE_EPSILON {
        return None;
    }

    let old_size = window.size();
    let keeps_size = window.is_maximized() || window.is_fullscreen();
    let size = fit.filter(|_| !keeps_size).and_then(|fit| {
        (old_size.width > 0 && old_size.height > 0)
            .then(|| fit(resized_for_scale(old_size, current, target), target))
    });
    set_scale(window, target);
    if let Some(size) = size {
        // En píxeles físicos: un tamaño lógico lo convertiría winit con la escala de Windows sola.
        window.set_size(size);
    } else if keeps_size && old_size.width > 0 && old_size.height > 0 {
        // El tamaño en píxeles es el mismo, pero su tamaño lógico cambió. Sin avisarlo, Slint cree
        // que la ventana no mide lo que debería y le pide a winit un tamaño que la desmaximiza.
        window.dispatch_event(slint::platform::WindowEvent::Resized {
            size: old_size.to_logical(target),
        });
    }
    Some(Applied { size })
}

/// Tamaño exacto de una ventana que se dimensiona sola, como la principal (`place_centered`).
///
/// Slint recalcula las restricciones de tamaño de la ventana cuando cambian (el alto de la
/// principal cambia con sus tarjetas) y, si el tamaño actual no las cumple al milímetro, pide uno
/// lógico que winit convierte con la escala de Windows sola. Con una escala de Windows por un
/// porcentaje, casi siempre queda un resto (460 px × 1,4375 = 661,25) y la ventana termina más
/// chica de lo pedido. Aquí se guarda el tamaño que se pidió en píxeles y, si llega un cambio de
/// tamaño distinto, se vuelve a pedir el correcto en el acto, sin que Slint llegue a verlo.
#[derive(Debug, Default)]
pub struct FixedSize {
    wanted: Cell<Option<PhysicalSize>>,
    corrections_left: Cell<u8>,
}

/// Cuántos cambios de tamaño ajenos se corrigen seguidos antes de rendirse (que Windows no deje
/// llegar al tamaño pedido no debe convertirse en un ciclo).
const MAX_CORRECTIONS: u8 = 3;

impl FixedSize {
    /// Pide el tamaño y lo da por el correcto desde ahora.
    pub fn set(&self, window: &Window, size: PhysicalSize) {
        self.remember(size);
        window.set_size(size);
    }

    fn remember(&self, size: PhysicalSize) {
        self.wanted.set(Some(size));
        self.corrections_left.set(MAX_CORRECTIONS);
    }

    /// Deja de vigilar el tamaño: Windows cambió la escala de la ventana y winit la va a dimensionar
    /// por su cuenta. El próximo [`FixedSize::set`] vuelve a fijarlo.
    pub fn forget(&self) {
        self.wanted.set(None);
    }

    /// Para el filtro de eventos de winit de la ventana. Si `event` es un cambio de tamaño distinto
    /// del pedido, vuelve a pedir el correcto y devuelve `true`: el filtro debe responder
    /// `PreventDefault`, para que Slint no registre el tamaño equivocado.
    pub fn guard(&self, window: &Window, event: &WindowEvent) -> bool {
        let WindowEvent::Resized(size) = event else {
            return false;
        };
        let Some(wanted) = self.correction_for((size.width, size.height)) else {
            return false;
        };
        window.with_winit_window(|native| {
            let _ = native.request_inner_size(NativeSize::new(wanted.width, wanted.height));
        });
        true
    }

    /// El tamaño que hay que volver a pedir si la ventana pasó a medir `size`.
    fn correction_for(&self, size: (u32, u32)) -> Option<PhysicalSize> {
        let wanted = self.wanted.get()?;
        // Una ventana minimizada llega con tamaño cero: no hay nada que corregir.
        if size.0 == 0 || size.1 == 0 {
            return None;
        }
        if size == (wanted.width, wanted.height) {
            // Llegó el tamaño pedido: se recarga el cupo de correcciones.
            self.corrections_left.set(MAX_CORRECTIONS);
            return None;
        }
        let left = self.corrections_left.get();
        if left == 0 {
            return None;
        }
        self.corrections_left.set(left - 1);
        Some(wanted)
    }
}

fn set_scale(window: &Window, scale_factor: f32) {
    window.dispatch_event(slint::platform::WindowEvent::ScaleFactorChanged { scale_factor });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_effective_scale_multiplies_windows_scale_by_the_percentage() {
        assert_eq!(effective_scale(1.0, 100), 1.0);
        assert_eq!(effective_scale(1.0, 115), 1.15);
        assert_eq!(effective_scale(1.25, 150), 1.875);
        assert_eq!(effective_scale(2.0, 125), 2.5);
        // Con 100 % la escala es exactamente la de Windows: nada cambia para quien no lo toca.
        for system in [1.0, 1.25, 1.5, 1.75, 2.0, 2.25, 3.0] {
            assert_eq!(effective_scale(system, 100), system);
        }
    }

    #[test]
    fn the_percentage_is_validated_and_defaults_to_115() {
        // Las pruebas corren en paralelo y comparten `PERCENT`: todo lo que lo toca va en esta.
        assert_eq!(DEFAULT_UI_SCALE, 115);
        for percent in UI_SCALES {
            set_percent(percent);
            assert_eq!(super::percent(), percent);
        }
        for invalid in [0, 99, 130, 200, u32::MAX] {
            set_percent(invalid);
            assert_eq!(super::percent(), DEFAULT_UI_SCALE, "{invalid}");
        }
        set_percent(DEFAULT_UI_SCALE);
    }

    #[test]
    fn resizing_keeps_the_logical_size() {
        // Una ventana de 860 × 620 lógicos a 125 %: pasa a 115 % de más.
        let at_125 = PhysicalSize::new(1075, 775);
        let resized = resized_for_scale(at_125, 1.25, effective_scale(1.25, 115));
        // 860 × 1,4375 = 1236,25 y 620 × 1,4375 = 891,25.
        assert_eq!(resized, PhysicalSize::new(1236, 891));
        // Y de vuelta, sin perder un píxel.
        assert_eq!(resized_for_scale(resized, 1.4375, 1.25), at_125);
    }

    #[test]
    fn growing_and_shrinking_follow_the_ratio_between_scales() {
        let size = PhysicalSize::new(400, 300);
        assert_eq!(
            resized_for_scale(size, 1.0, 1.15),
            PhysicalSize::new(460, 345)
        );
        assert_eq!(
            resized_for_scale(size, 1.5, 1.0),
            PhysicalSize::new(267, 200)
        );
        assert_eq!(resized_for_scale(size, 1.0, 1.0), size);
    }

    #[test]
    fn a_zero_scale_leaves_the_size_alone() {
        let size = PhysicalSize::new(400, 300);
        assert_eq!(resized_for_scale(size, 0.0, 1.5), size);
        assert_eq!(resized_for_scale(size, 1.5, 0.0), size);
    }

    #[test]
    fn a_window_is_moved_only_as_much_as_needed_to_fit() {
        let work = (0, 0, 1920, 1040);
        // Ya cabe: no se toca.
        assert_eq!(keep_inside((100, 50), (800, 600), work), (100, 50));
        // Se sale por la derecha y por abajo.
        assert_eq!(keep_inside((1500, 800), (800, 600), work), (1120, 440));
        // Se sale por la izquierda y por arriba (monitor con coordenadas negativas).
        assert_eq!(keep_inside((-50, -20), (800, 600), work), (0, 0));
        // Más grande que el área de trabajo: gana el borde superior izquierdo.
        assert_eq!(keep_inside((300, 300), (2500, 1200), work), (0, 0));
        // Segundo monitor a la derecha y más arriba.
        let second = (1920, -200, 3840, 880);
        assert_eq!(keep_inside((3500, 500), (800, 600), second), (3040, 280));
    }

    #[test]
    fn an_unexpected_size_is_corrected_a_few_times_and_the_right_one_recharges() {
        let guard = FixedSize::default();
        // Sin tamaño pedido no vigila nada.
        assert_eq!(guard.correction_for((576, 500)), None);

        let wanted = PhysicalSize::new(661, 575);
        guard.remember(wanted);
        assert_eq!(guard.correction_for((661, 575)), None);
        for _ in 0..MAX_CORRECTIONS {
            assert_eq!(guard.correction_for((576, 500)), Some(wanted));
        }
        // Si Windows no deja llegar al tamaño pedido, se rinde en vez de entrar en un ciclo.
        assert_eq!(guard.correction_for((576, 500)), None);
        // Cuando llega el tamaño pedido, vuelve a corregir.
        assert_eq!(guard.correction_for((661, 575)), None);
        assert_eq!(guard.correction_for((576, 500)), Some(wanted));

        guard.forget();
        assert_eq!(guard.correction_for((576, 500)), None);
    }

    #[test]
    fn a_minimized_window_is_not_corrected() {
        let guard = FixedSize::default();
        guard.remember(PhysicalSize::new(661, 575));
        assert_eq!(guard.correction_for((0, 0)), None);
        assert_eq!(guard.correction_for((0, 575)), None);
        assert_eq!(guard.correction_for((661, 0)), None);
    }

    #[test]
    fn fitting_for_a_monitor_compares_in_that_monitors_pixels() {
        // Mismo monitor: se recorta a lo que cabe, o no se toca.
        let available = (1366, 700);
        let scale = effective_scale(1.0, 150);
        assert_eq!(
            fit_for_monitor(PhysicalSize::new(1290, 930), scale, scale, available),
            PhysicalSize::new(1290, 700)
        );
        assert_eq!(
            fit_for_monitor(PhysicalSize::new(800, 600), scale, scale, available),
            PhysicalSize::new(800, 600)
        );
        // La ventana está en un monitor a 100 % y se abre en otro a 200 %: 700 × 500 píxeles de
        // allá son 350 × 250 de acá, así que un tamaño de 1000 × 800 acá (2000 × 1600 allá) no
        // cabe en 1366 × 700 y se recorta a 683 × 350 acá (1366 × 700 allá).
        let fitted = fit_for_monitor(PhysicalSize::new(1000, 800), 1.0, 2.0, available);
        assert_eq!(fitted, PhysicalSize::new(683, 350));
        // Y al revés: 1500 × 900 acá (escala 2) son 750 × 450 en un monitor a escala 1, que sí
        // caben aunque acá superen los 1366 píxeles.
        assert_eq!(
            fit_for_monitor(PhysicalSize::new(1500, 900), 2.0, 1.0, available),
            PhysicalSize::new(1500, 900)
        );
    }

    #[test]
    fn fitting_never_grows_a_window() {
        let work = (1366, 728);
        assert_eq!(
            fit_inside(PhysicalSize::new(1290, 930), work),
            PhysicalSize::new(1290, 728)
        );
        assert_eq!(
            fit_inside(PhysicalSize::new(1500, 600), work),
            PhysicalSize::new(1366, 600)
        );
        assert_eq!(
            fit_inside(PhysicalSize::new(800, 600), work),
            PhysicalSize::new(800, 600)
        );
    }
}
