//! Atajos globales con `RegisterHotKey`, escuchados en un hilo propio.
//!
//! Por qué un hilo propio: `RegisterHotKey` sin ventana deja `WM_HOTKEY` en la cola del hilo que lo
//! registró, y el event loop de winit descarta los mensajes de hilo (no tienen ventana destino). Un
//! hilo con su propio `GetMessageW` los recibe sin depender de la UI. Quien llama decide cómo pasar
//! el aviso a la UI (por ejemplo, con `slint::invoke_from_event_loop`).
#![allow(unsafe_code)]

use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};

use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_HOTKEY, WM_QUIT, WM_USER,
};

/// Combinación de teclas, por ejemplo `Alt+Shift+T`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hotkey {
    modifiers: u32,
    /// Código de tecla virtual de Windows (VK_*).
    key: u32,
}

impl Hotkey {
    /// Lee el formato de la configuración: modificadores (`Ctrl`, `Alt`, `Shift`, `Win`) y una tecla
    /// (`A`–`Z`, `0`–`9`, `F1`–`F24`, `Space`), separados por `+`. No distingue mayúsculas.
    pub fn parse(text: &str) -> Result<Self, HotkeyError> {
        let invalid = || HotkeyError::Invalid(text.to_owned());
        let mut modifiers = 0;
        let mut key = None;
        for part in text.split('+').map(str::trim) {
            let lower = part.to_ascii_lowercase();
            let modifier = match lower.as_str() {
                "ctrl" | "control" => Some(MOD_CONTROL),
                "alt" => Some(MOD_ALT),
                "shift" => Some(MOD_SHIFT),
                "win" => Some(MOD_WIN),
                _ => None,
            };
            if let Some(modifier) = modifier {
                modifiers |= modifier.0;
                continue;
            }
            if key.is_some() {
                return Err(invalid());
            }
            key = Some(virtual_key(&lower).ok_or_else(invalid)?);
        }
        // Sin modificador el atajo taparía una tecla normal en todas las apps.
        match key {
            Some(key) if modifiers != 0 => Ok(Self { modifiers, key }),
            _ => Err(invalid()),
        }
    }
}

fn virtual_key(name: &str) -> Option<u32> {
    let bytes = name.as_bytes();
    match bytes {
        [c] if c.is_ascii_lowercase() => Some(u32::from(c.to_ascii_uppercase())),
        [c] if c.is_ascii_digit() => Some(u32::from(*c)),
        _ if name == "space" => Some(0x20),
        [b'f', ..] => match name[1..].parse::<u32>() {
            Ok(n @ 1..=24) => Some(0x6F + n), // VK_F1 = 0x70
            _ => None,
        },
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotkeyError {
    Invalid(String),
    /// Otra app ya registró la combinación, o Windows la rechazó.
    Unavailable {
        hotkey: String,
        reason: String,
    },
    /// No se pudo arrancar el hilo de escucha.
    Thread(String),
}

impl fmt::Display for HotkeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(text) => write!(f, "atajo no válido: {text:?}"),
            Self::Unavailable { hotkey, reason } => {
                write!(f, "no se pudo registrar el atajo {hotkey}: {reason}")
            }
            Self::Thread(reason) => write!(f, "no se pudo iniciar la escucha de atajos: {reason}"),
        }
    }
}

impl std::error::Error for HotkeyError {}

/// Escucha atajos mientras exista. Al soltarse, los libera y termina su hilo.
pub struct HotkeyListener {
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

impl HotkeyListener {
    /// Registra los atajos y llama a `on_press` con el índice del atajo en `hotkeys` cada vez que se
    /// pulsa. `on_press` corre en el hilo de escucha. Devuelve también los atajos que no se pudieron
    /// registrar; los demás funcionan igual.
    pub fn start(
        hotkeys: Vec<(String, Hotkey)>,
        on_press: impl Fn(usize) + Send + 'static,
    ) -> Result<(Self, Vec<HotkeyError>), HotkeyError> {
        let (ready_tx, ready_rx) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("nawisimi-hotkeys".into())
            .spawn(move || listen(&hotkeys, &on_press, &ready_tx))
            .map_err(|error| HotkeyError::Thread(error.to_string()))?;
        let (thread_id, failures) = ready_rx
            .recv()
            .map_err(|error| HotkeyError::Thread(error.to_string()))?;
        Ok((
            Self {
                thread_id,
                thread: Some(thread),
            },
            failures,
        ))
    }
}

impl Drop for HotkeyListener {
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

fn listen(
    hotkeys: &[(String, Hotkey)],
    on_press: &dyn Fn(usize),
    ready: &mpsc::Sender<(u32, Vec<HotkeyError>)>,
) {
    let mut msg = MSG::default();
    // SAFETY: llamadas Win32 sobre la cola de este mismo hilo; `msg` vive durante cada llamada y
    // los atajos se registran y se liberan en este hilo, el único que los usa.
    unsafe {
        // Crea la cola de mensajes antes de avisar: PostThreadMessageW falla si aún no existe.
        let _ = PeekMessageW(&mut msg, None, WM_USER, WM_USER, PM_NOREMOVE);

        let mut failures = Vec::new();
        let mut registered = Vec::new();
        for (index, (name, hotkey)) in hotkeys.iter().enumerate() {
            let id = index as i32;
            let modifiers = HOT_KEY_MODIFIERS(hotkey.modifiers) | MOD_NOREPEAT;
            match RegisterHotKey(None, id, modifiers, hotkey.key) {
                Ok(()) => registered.push(id),
                Err(error) => failures.push(HotkeyError::Unavailable {
                    hotkey: name.clone(),
                    reason: error.message(),
                }),
            }
        }
        // Si quien llamó ya no espera, no tiene sentido seguir: se liberan los atajos antes de salir
        // (si no, quedarían registrados hasta que termine el hilo).
        let keep_listening = ready.send((GetCurrentThreadId(), failures)).is_ok();

        // GetMessageW devuelve 0 con WM_QUIT y -1 si falla.
        while keep_listening && GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if msg.message == WM_HOTKEY {
                // Un pánico en `on_press` mataría este hilo y la app se quedaría sin atajos.
                let _ = catch_unwind(AssertUnwindSafe(|| on_press(msg.wParam.0)));
            }
        }

        for id in registered {
            let _ = UnregisterHotKey(None, id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_modifiers_and_key() {
        let hotkey = Hotkey::parse("Alt + shift+T").ok();
        assert_eq!(
            hotkey,
            Some(Hotkey {
                modifiers: MOD_ALT.0 | MOD_SHIFT.0,
                key: u32::from(b'T')
            })
        );
        assert_eq!(
            Hotkey::parse("Ctrl+F12").ok().map(|hotkey| hotkey.key),
            Some(0x7B)
        );
        assert_eq!(
            Hotkey::parse("Win+Space").ok().map(|hotkey| hotkey.key),
            Some(0x20)
        );
    }

    #[test]
    fn rejects_invalid_hotkeys() {
        for text in ["T", "Alt", "Alt+T+G", "Alt+F25", "Alt+Enter", ""] {
            assert!(Hotkey::parse(text).is_err(), "{text:?} debería fallar");
        }
    }

    /// Ignorada en la CI: registrar atajos necesita una sesión con escritorio. No envía teclas; usa
    /// una combinación que ninguna app suele tomar.
    #[test]
    #[ignore]
    fn listener_registers_reports_conflicts_and_stops() {
        let hotkey = Hotkey::parse("Ctrl+Alt+Shift+F24").ok();
        assert!(hotkey.is_some());
        let Some(hotkey) = hotkey else { return };
        let entries = || vec![("Ctrl+Alt+Shift+F24".to_owned(), hotkey)];

        let first = HotkeyListener::start(entries(), |_| {});
        assert!(matches!(&first, Ok((_, failures)) if failures.is_empty()));
        // El mismo atajo en otro hilo ya está ocupado: se informa y no es un error fatal.
        let second = HotkeyListener::start(entries(), |_| {});
        assert!(
            matches!(&second, Ok((_, failures)) if matches!(failures.as_slice(), [HotkeyError::Unavailable { .. }]))
        );
        // Al soltar el primero (con su join), el atajo queda libre otra vez.
        drop(first);
        drop(second);
        let third = HotkeyListener::start(entries(), |_| {});
        assert!(matches!(&third, Ok((_, failures)) if failures.is_empty()));
    }
}
