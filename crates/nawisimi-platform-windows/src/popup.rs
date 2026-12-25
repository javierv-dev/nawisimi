//! Ventana emergente en el monitor del cursor, que puede mostrarse sin robar el foco.
//!
//! Slint muestra sus ventanas con `ShowWindow(SW_SHOW)`, que activa la ventana. Para que la app de
//! origen conserve el foco (y su selección), aquí se muestran y ocultan con Win32 directamente.
#![allow(unsafe_code)] // llamadas a la API de Win32; cada bloque explica por qué es seguro

use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    MonitorFromWindow,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_MOUSE, SendInput, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GWL_EXSTYLE, GetAncestor, GetCursorPos, GetForegroundWindow, GetWindowLongPtrW,
    GetWindowTextW, HWND_TOPMOST, IsWindowVisible, SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WindowFromPoint,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl From<RECT> for Rect {
    fn from(rect: RECT) -> Self {
        Self {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        }
    }
}

impl Rect {
    pub fn width(&self) -> i32 {
        self.right - self.left
    }

    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }
}

/// Un monitor: su área y su escala.
#[derive(Debug, Clone, Copy)]
pub struct MonitorArea {
    /// Monitor completo, en píxeles físicos.
    pub bounds: Rect,
    /// Área de trabajo del monitor, sin la barra de tareas, en píxeles físicos.
    pub work_area: Rect,
    /// Escala del monitor: 1.0 a 96 ppp, 1.25 a 120 ppp.
    pub scale: f32,
}

/// Dónde está el cursor y cómo es el monitor que lo contiene.
#[derive(Debug, Clone, Copy)]
pub struct CursorMonitor {
    pub cursor: (i32, i32),
    /// Monitor completo, en píxeles físicos.
    pub bounds: Rect,
    /// Área de trabajo del monitor, sin la barra de tareas, en píxeles físicos.
    pub work_area: Rect,
    /// Escala del monitor: 1.0 a 96 ppp, 1.25 a 120 ppp.
    pub scale: f32,
}

impl CursorMonitor {
    /// El monitor, sin la posición del cursor.
    pub fn area(&self) -> MonitorArea {
        MonitorArea {
            bounds: self.bounds,
            work_area: self.work_area,
            scale: self.scale,
        }
    }
}

pub fn cursor_monitor() -> Option<CursorMonitor> {
    let mut point = POINT::default();
    // SAFETY: `point` es una variable local válida durante la llamada.
    unsafe { GetCursorPos(&mut point) }.ok()?;
    // SAFETY: MonitorFromPoint no recibe punteros; con DEFAULTTONEAREST siempre devuelve un monitor.
    let monitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) };
    let area = monitor_area(monitor)?;
    Some(CursorMonitor {
        cursor: (point.x, point.y),
        bounds: area.bounds,
        work_area: area.work_area,
        scale: area.scale,
    })
}

/// El monitor donde está la ventana (el que más la contiene). Al abrir una ventana sirve el del
/// cursor, que es adonde se va a centrar; con la ventana ya abierta, este.
pub fn window_monitor(raw: isize) -> Option<MonitorArea> {
    // SAFETY: MonitorFromWindow no recibe punteros; con DEFAULTTONEAREST siempre devuelve un
    // monitor, incluso si el HWND ya no existe.
    let monitor = unsafe { MonitorFromWindow(hwnd(raw), MONITOR_DEFAULTTONEAREST) };
    monitor_area(monitor)
}

fn monitor_area(monitor: HMONITOR) -> Option<MonitorArea> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` es local y tiene `cbSize` correcto, como exige la API.
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return None;
    }
    let (mut dpi_x, mut dpi_y) = (96, 96);
    // SAFETY: las salidas son variables locales; si la llamada falla se queda la escala 1.0.
    let _ = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
    Some(MonitorArea {
        bounds: info.rcMonitor.into(),
        work_area: info.rcWork.into(),
        scale: dpi_x as f32 / 96.0,
    })
}

/// Esquina superior izquierda para centrar la ventana en el área de trabajo (el monitor del
/// cursor, sin la barra de tareas). Si no cabe, gana el borde superior izquierdo.
pub fn centered_origin(size: (i32, i32), work: Rect) -> (i32, i32) {
    let (width, height) = size;
    let x = work.left + (work.right - work.left - width) / 2;
    let y = work.top + (work.bottom - work.top - height) / 2;
    (x.max(work.left), y.max(work.top))
}

fn hwnd(raw: isize) -> HWND {
    HWND(raw as *mut _)
}

/// Marca la ventana para que no se active al mostrarla ni al hacer clic, y la saca de la barra de
/// tareas y de Alt+Tab.
pub fn set_no_activate(raw: isize, enabled: bool) {
    let window = hwnd(raw);
    let bits = (WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0) as isize;
    // SAFETY: no hay memoria en juego, solo un HWND: si ya no existe, Windows rechaza las llamadas
    // sin efectos. Solo se leen y escriben los estilos de la ventana.
    unsafe {
        let style = GetWindowLongPtrW(window, GWL_EXSTYLE);
        let style = if enabled { style | bits } else { style & !bits };
        SetWindowLongPtrW(window, GWL_EXSTYLE, style);
    }
}

/// Muestra la ventana encima de las demás. Con `activate == false` el foco se queda donde estaba.
/// Devuelve si la ventana quedó activa: Windows puede negarle el foco.
pub fn show(raw: isize, activate: bool) -> bool {
    let window = hwnd(raw);
    // SAFETY: las llamadas no reciben punteros; con un HWND que ya no existe, solo fallan. Su
    // resultado se ignora a propósito: mostrar es de mejor esfuerzo y no hay nada que reintentar.
    unsafe {
        let _ = ShowWindow(window, if activate { SW_SHOW } else { SW_SHOWNOACTIVATE });
        let _ = SetWindowPos(
            window,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        if !activate {
            return false;
        }
        let _ = SetForegroundWindow(window);
        if GetForegroundWindow() != window {
            // Windows solo cede el foco al proceso que recibió la última entrada. Leer la selección
            // tarda, y soltar el atajo ya cuenta como entrada para la otra app. Un evento de mouse
            // vacío (no mueve ni pulsa nada) vuelve a poner a nawisimi como el último.
            let nothing = INPUT {
                r#type: INPUT_MOUSE,
                ..Default::default()
            };
            SendInput(&[nothing], size_of::<INPUT>() as i32);
            let _ = SetForegroundWindow(window);
        }
        GetForegroundWindow() == window
    }
}

pub fn hide(raw: isize) {
    // SAFETY: sin punteros; ocultar no libera la ventana y con un HWND inválido solo falla.
    unsafe {
        let _ = ShowWindow(hwnd(raw), SW_HIDE);
    }
}

pub fn is_visible(raw: isize) -> bool {
    // SAFETY: solo consulta el estado de la ventana; un HWND inválido da `false`.
    unsafe { IsWindowVisible(hwnd(raw)) }.as_bool()
}

/// Detecta clics fuera de una ventana que está visible sin foco: Windows no le avisa de ellos, y
/// si el clic cae en la app que ya estaba activa ni siquiera cambia la ventana activa.
///
/// Se consulta cada pocos milisegundos en vez de instalar un gancho global del mouse, que correría
/// con cada movimiento y suele despertar sospechas en los antivirus.
pub struct OutsideClicks {
    window: isize,
    was_down: [bool; MOUSE_BUTTONS.len()],
}

const MOUSE_BUTTONS: [i32; 3] = [
    VK_LBUTTON.0 as i32,
    VK_RBUTTON.0 as i32,
    VK_MBUTTON.0 as i32,
];

impl OutsideClicks {
    /// Empieza a vigilar. Los clics anteriores no cuentan, ni un botón que siga presionado.
    pub fn watch(raw: isize) -> Self {
        Self {
            window: raw,
            was_down: MOUSE_BUTTONS.map(|button| is_down(button_state(button))),
        }
    }

    /// Si desde la consulta anterior se presionó un botón del mouse fuera de la ventana.
    pub fn poll(&mut self) -> bool {
        let mut pressed = false;
        // Se consultan todos los botones, aunque el primero ya responda: cada lectura consume su
        // marca de «presionado».
        for (button, was_down) in MOUSE_BUTTONS.iter().zip(&mut self.was_down) {
            let state = button_state(*button);
            pressed |= is_new_press(state, *was_down);
            *was_down = is_down(state);
        }
        pressed && !cursor_is_over(self.window)
    }
}

fn button_state(button: i32) -> i16 {
    // SAFETY: GetAsyncKeyState no recibe punteros; solo consulta el estado del botón.
    unsafe { GetAsyncKeyState(button) }
}

/// El bit alto indica que el botón está presionado ahora.
fn is_down(state: i16) -> bool {
    state < 0
}

/// El bit bajo indica que se presionó desde la lectura anterior: cubre los toques del panel
/// táctil, que pueden empezar y terminar entre dos consultas.
fn is_new_press(state: i16, was_down: bool) -> bool {
    !was_down && (is_down(state) || state & 1 != 0)
}

fn cursor_is_over(raw: isize) -> bool {
    let mut point = POINT::default();
    // SAFETY: `point` es una variable local válida durante la llamada; las otras dos no reciben
    // punteros y aceptan un HWND nulo.
    unsafe {
        GetCursorPos(&mut point).is_ok()
            && GetAncestor(WindowFromPoint(point), GA_ROOT) == hwnd(raw)
    }
}

/// HWND y título de la ventana activa. Sirve para comprobar quién tiene el foco.
pub fn foreground_window() -> (isize, String) {
    // SAFETY: GetForegroundWindow no recibe argumentos; puede devolver un HWND nulo.
    let window = unsafe { GetForegroundWindow() };
    let mut buffer = [0u16; 256];
    // SAFETY: el búfer es local y la API escribe como máximo su longitud.
    let len = unsafe { GetWindowTextW(window, &mut buffer) }.max(0) as usize;
    (window.0 as isize, String::from_utf16_lossy(&buffer[..len]))
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Rect = Rect {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1040,
    };

    #[test]
    fn a_press_counts_once_even_if_it_ended_between_two_polls() {
        const DOWN: i16 = i16::MIN;
        assert!(is_new_press(DOWN, false));
        assert!(is_new_press(DOWN | 1, false));
        assert!(is_new_press(1, false), "toque breve, ya soltado");
        assert!(!is_new_press(DOWN, true), "sigue presionado");
        assert!(!is_new_press(0, true), "se soltó");
        assert!(!is_new_press(0, false));
    }

    #[test]
    fn centers_in_the_work_area() {
        assert_eq!(centered_origin((400, 300), WORK), (760, 370));
    }

    #[test]
    fn centers_on_a_second_monitor() {
        let second = Rect {
            left: 1920,
            top: -200,
            right: 3840,
            bottom: 880,
        };
        assert_eq!(centered_origin((400, 300), second), (2680, 190));
    }

    #[test]
    fn larger_than_the_work_area_keeps_the_top_left_corner_visible() {
        assert_eq!(centered_origin((2500, 1200), WORK), (0, 0));
    }
}
