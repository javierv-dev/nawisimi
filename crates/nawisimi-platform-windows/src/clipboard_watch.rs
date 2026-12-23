//! Cuándo cambió el portapapeles por última vez.
//!
//! Sirve de respaldo para traducir en terminales: allí no se puede enviar Ctrl+C (interrumpiría el
//! programa) y las apps de terminal (Claude Code, por ejemplo) dibujan su propia selección, que
//! UI Automation no ve. Pero esas apps copian lo seleccionado al portapapeles y lo avisan, así que
//! el texto que el usuario quiere traducir está ahí, recién copiado.
//!
//! Por qué un escucha (`AddClipboardFormatListener`) y no un hilo que consulte
//! `GetClipboardSequenceNumber` cada tanto: no gasta nada mientras el portapapeles no cambia y da el
//! instante exacto del cambio. Cuesta una ventana solo de mensajes en un hilo propio, igual que
//! `hotkeys`; se crea con clase propia porque Windows puede entregar `WM_CLIPBOARDUPDATE` enviado
//! (no encolado) y la clase del sistema lo ignoraría.
//!
//! Solo se guarda el instante, nunca el contenido.
#![allow(unsafe_code)]

use std::fmt;
use std::sync::mpsc;
use std::sync::{Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, RemoveClipboardFormatListener,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, HWND_MESSAGE,
    MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, RegisterClassW, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_CLIPBOARDUPDATE, WM_QUIT, WM_USER, WNDCLASSW,
};
use windows::core::w;

use crate::clipboard;

/// Cuánto vale un cambio del portapapeles como «lo acaba de copiar». Una app de terminal copia al
/// seleccionar y el usuario tarda unos segundos en pulsar el atajo; con 30 s sobra para eso y no
/// alcanza para que un portapapeles viejo (de otra tarea) se traduzca por error.
pub const RECENT_WINDOW: Duration = Duration::from_secs(30);

/// Instante del último cambio visto por el escucha. `None` hasta el primer cambio: lo que ya estaba
/// en el portapapeles al arrancar tiene una edad desconocida y no se toma por reciente.
static LAST_CHANGE: Mutex<Option<Instant>> = Mutex::new(None);

/// Hace cuánto cambió el portapapeles, si fue dentro de [`RECENT_WINDOW`] y el contenido actual no
/// lo dejó nawisimi misma. `None` si no hay escucha activa.
pub fn recent_change() -> Option<Duration> {
    let last_change = *LAST_CHANGE.lock().unwrap_or_else(PoisonError::into_inner);
    recent_age(
        last_change,
        Instant::now(),
        RECENT_WINDOW,
        clipboard::sequence_number(),
        clipboard::own_sequence(),
    )
}

/// Decide si el portapapeles cambió «hace poco» y devuelve la edad del cambio.
///
/// El contenido que nawisimi dejó al restaurar el portapapeles o al copiar (`own_sequence`) no cuenta:
/// no lo copió el usuario. Si el número actual coincide con el propio, nadie lo cambió después.
fn recent_age(
    last_change: Option<Instant>,
    now: Instant,
    window: Duration,
    current_sequence: u32,
    own_sequence: u32,
) -> Option<Duration> {
    // El 0 lo devuelve Windows cuando no puede dar el número: no se puede afirmar nada.
    if current_sequence == 0 || current_sequence == own_sequence {
        return None;
    }
    let age = now.saturating_duration_since(last_change?);
    (age <= window).then_some(age)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardWatchError(String);

impl fmt::Display for ClipboardWatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "no se pudo vigilar el portapapeles: {}", self.0)
    }
}

impl std::error::Error for ClipboardWatchError {}

/// Escucha los cambios del portapapeles mientras exista. Al soltarse, termina su hilo.
pub struct ClipboardWatcher {
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

impl ClipboardWatcher {
    /// Arranca el hilo y espera a saber si el escucha quedó registrado.
    pub fn start() -> Result<Self, ClipboardWatchError> {
        let (ready_tx, ready_rx) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("nawisimi-clipboard".into())
            .spawn(move || listen(&ready_tx))
            .map_err(|error| ClipboardWatchError(error.to_string()))?;
        match ready_rx.recv() {
            Ok(Ok(thread_id)) => Ok(Self {
                thread_id,
                thread: Some(thread),
            }),
            Ok(Err(reason)) => {
                let _ = thread.join();
                Err(ClipboardWatchError(reason))
            }
            Err(error) => Err(ClipboardWatchError(error.to_string())),
        }
    }
}

impl Drop for ClipboardWatcher {
    fn drop(&mut self) {
        // SAFETY: solo envía WM_QUIT a la cola del hilo de escucha, que existe hasta el join.
        let posted = unsafe {
            PostThreadMessageW(
                self.thread_id,
                WM_QUIT,
                Default::default(),
                Default::default(),
            )
        };
        if posted.is_ok()
            && let Some(thread) = self.thread.take()
        {
            let _ = thread.join();
        }
    }
}

/// Cuerpo del hilo: crea la ventana, se registra como escucha y atiende mensajes hasta WM_QUIT.
fn listen(ready: &mpsc::Sender<Result<u32, String>>) {
    let mut msg = MSG::default();
    // SAFETY: llamadas Win32 sobre la cola y la ventana de este mismo hilo; `msg` vive durante cada
    // llamada y la ventana se crea y se destruye aquí.
    unsafe {
        // Crea la cola de mensajes antes de avisar: PostThreadMessageW falla si aún no existe.
        let _ = PeekMessageW(&mut msg, None, WM_USER, WM_USER, PM_NOREMOVE);

        let window = match create_window() {
            Ok(window) => window,
            Err(error) => {
                let _ = ready.send(Err(error.message()));
                return;
            }
        };
        if let Err(error) = AddClipboardFormatListener(window) {
            let _ = DestroyWindow(window);
            let _ = ready.send(Err(error.message()));
            return;
        }
        let keep_listening = ready.send(Ok(GetCurrentThreadId())).is_ok();

        // GetMessageW devuelve 0 con WM_QUIT y -1 si falla.
        while keep_listening && GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            DispatchMessageW(&msg);
        }

        let _ = RemoveClipboardFormatListener(window);
        let _ = DestroyWindow(window);
    }
}

/// Ventana solo de mensajes con `window_proc` como procedimiento.
///
/// SAFETY: llamar desde el hilo que va a atender sus mensajes.
unsafe fn create_window() -> Result<HWND, windows::core::Error> {
    // SAFETY: las cadenas son literales estáticas; `class` solo se lee durante RegisterClassW.
    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: w!("NawisimiClipboardWatch"),
            ..Default::default()
        };
        // Si la clase ya existe (un segundo escucha), CreateWindowExW la reutiliza; si falló por
        // otra causa, CreateWindowExW informa el error.
        RegisterClassW(&class);
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("NawisimiClipboardWatch"),
            None,
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(instance),
            None,
        )
    }
}

/// Anota el instante de cada cambio; el resto lo resuelve Windows.
unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_CLIPBOARDUPDATE {
        *LAST_CHANGE.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
        return LRESULT(0);
    }
    // SAFETY: reenvía los mismos argumentos que Windows entregó a este procedimiento.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    const WINDOW: Duration = Duration::from_secs(30);

    #[test]
    fn a_change_inside_the_window_is_recent() {
        let now = Instant::now();
        let changed = now.checked_sub(Duration::from_secs(5));
        assert_eq!(
            recent_age(changed, now, WINDOW, 10, 4),
            Some(Duration::from_secs(5))
        );
        // El límite cuenta como reciente; un instante después, no.
        let edge = now.checked_sub(WINDOW);
        assert_eq!(recent_age(edge, now, WINDOW, 10, 4), Some(WINDOW));
        let late = now.checked_sub(WINDOW + Duration::from_millis(1));
        assert_eq!(recent_age(late, now, WINDOW, 10, 4), None);
    }

    #[test]
    fn no_change_seen_is_not_recent() {
        assert_eq!(recent_age(None, Instant::now(), WINDOW, 10, 4), None);
    }

    #[test]
    fn content_left_by_nawisimi_is_not_recent() {
        let now = Instant::now();
        let changed = now.checked_sub(Duration::from_secs(1));
        // Mismo número que dejó nawisimi: nadie lo cambió después.
        assert_eq!(recent_age(changed, now, WINDOW, 7, 7), None);
        // Otra app copió después de nawisimi: el número ya no coincide.
        assert!(recent_age(changed, now, WINDOW, 8, 7).is_some());
        // Nawisimi aún no escribió (propio = 0): cualquier cambio real cuenta.
        assert!(recent_age(changed, now, WINDOW, 8, 0).is_some());
    }

    #[test]
    fn sequence_zero_is_never_trusted() {
        let now = Instant::now();
        assert_eq!(recent_age(Some(now), now, WINDOW, 0, 0), None);
        assert_eq!(recent_age(Some(now), now, WINDOW, 0, 3), None);
    }

    #[test]
    fn a_change_in_the_future_counts_as_just_now() {
        // Si el reloj monótono se adelantó entre anotar y consultar, no debe fallar ni sumar edad.
        let now = Instant::now();
        let later = now + Duration::from_secs(1);
        assert_eq!(
            recent_age(Some(later), now, WINDOW, 9, 1),
            Some(Duration::ZERO)
        );
    }

    /// Toca el portapapeles real: guarda su contenido y lo restaura, pero se ignora por defecto para
    /// no interferir con el usuario. `cargo test -- --ignored`. Comprueba que el escucha ve los
    /// cambios y que lo escrito por nawisimi no cuenta como reciente.
    #[test]
    #[ignore = "usa el portapapeles real"]
    fn watcher_sees_changes_but_not_our_own_writes() {
        let watcher = ClipboardWatcher::start().unwrap();
        let owner = clipboard_owner();
        let backup = clipboard::Snapshot::take().unwrap();

        clipboard::write_text("nawisimi: prueba del escucha").unwrap();
        thread::sleep(Duration::from_millis(300));
        let seen = LAST_CHANGE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some();
        let recent = recent_change();

        backup.restore(owner.0).unwrap();
        drop(watcher);
        assert!(seen, "el escucha no registró el cambio");
        assert_eq!(recent, None, "una escritura propia no debe ser reciente");
    }

    /// Ventana dueña del portapapeles para restaurarlo (`Snapshot::restore` la exige).
    struct TestOwner(HWND);

    impl Drop for TestOwner {
        fn drop(&mut self) {
            // SAFETY: el HWND se creó en `clipboard_owner` y se destruye una vez, en el mismo hilo.
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }

    fn clipboard_owner() -> TestOwner {
        // SAFETY: clase del sistema y ventana solo de mensajes, como en `clipboard`.
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                None,
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
        };
        TestOwner(window.unwrap())
    }
}
