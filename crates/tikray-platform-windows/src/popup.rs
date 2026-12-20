//! Ventana emergente junto al cursor, que puede mostrarse sin robar el foco.
//!
//! Slint muestra sus ventanas con `ShowWindow(SW_SHOW)`, que activa la ventana. Para que la app de
//! origen conserve el foco (y su selección), aquí se muestran y ocultan con Win32 directamente.
#![allow(unsafe_code)] // llamadas a la API de Win32; cada bloque explica por qué es seguro

use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetCursorPos, GetForegroundWindow, GetWindowLongPtrW, GetWindowTextW,
    HWND_TOPMOST, IsWindowVisible, SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW,
};

/// Distancia entre el cursor y la esquina de la ventana, para no taparlo.
const CURSOR_GAP: i32 = 12;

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

pub fn cursor_monitor() -> Option<CursorMonitor> {
    let mut point = POINT::default();
    // SAFETY: `point` es una variable local válida durante la llamada.
    unsafe { GetCursorPos(&mut point) }.ok()?;
    // SAFETY: MonitorFromPoint no recibe punteros; con DEFAULTTONEAREST siempre devuelve un monitor.
    let monitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) };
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
    Some(CursorMonitor {
        cursor: (point.x, point.y),
        bounds: info.rcMonitor.into(),
        work_area: info.rcWork.into(),
        scale: dpi_x as f32 / 96.0,
    })
}

/// Esquina superior izquierda de la ventana: abajo a la derecha del cursor. Si no cabe, se pasa al
/// otro lado del cursor, y al final se ajusta para quedar dentro del área de trabajo.
pub fn popup_origin(cursor: (i32, i32), size: (i32, i32), work: Rect) -> (i32, i32) {
    let (cx, cy) = cursor;
    let (width, height) = size;
    let mut x = cx + CURSOR_GAP;
    if x + width > work.right {
        x = cx - CURSOR_GAP - width;
    }
    let mut y = cy + CURSOR_GAP;
    if y + height > work.bottom {
        y = cy - CURSOR_GAP - height;
    }
    // Si la ventana es más grande que el área, gana el borde superior izquierdo.
    x = x.min(work.right - width).max(work.left);
    y = y.min(work.bottom - height).max(work.top);
    (x, y)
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
pub fn show(raw: isize, activate: bool) {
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
        if activate {
            let _ = SetForegroundWindow(window);
        }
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
    fn below_right_of_cursor_when_it_fits() {
        assert_eq!(popup_origin((100, 100), (400, 300), WORK), (112, 112));
    }

    #[test]
    fn flips_to_the_other_side_near_the_bottom_right_corner() {
        assert_eq!(popup_origin((1900, 1000), (400, 300), WORK), (1488, 688));
    }

    #[test]
    fn stays_inside_the_work_area_of_a_second_monitor() {
        let second = Rect {
            left: 1920,
            top: -200,
            right: 3840,
            bottom: 880,
        };
        assert_eq!(popup_origin((1925, -195), (400, 300), second), (1937, -183));
        assert_eq!(popup_origin((3830, 870), (400, 300), second), (3418, 558));
    }

    #[test]
    fn larger_than_the_work_area_keeps_the_top_left_corner_visible() {
        assert_eq!(popup_origin((500, 500), (2500, 1200), WORK), (0, 0));
    }
}
