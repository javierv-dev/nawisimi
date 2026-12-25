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
    GetKeyState, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
    RegisterHotKey, UnregisterHotKey, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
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

/// Nombre de una tecla admitida, el que lee [`virtual_key`].
fn key_name(key: u32) -> Option<String> {
    match key {
        0x20 => Some("Space".to_owned()),
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(key).map(String::from),
        0x70..=0x87 => Some(format!("F{}", key - 0x6F)),
        _ => None,
    }
}

/// Teclas pulsadas en este momento, para elegir un atajo pulsándolo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldKeys {
    modifiers: u32,
    key: Option<String>,
}

impl HeldKeys {
    /// Lee el teclado. Se llama desde el hilo de la ventana con foco, al recibir una tecla:
    /// `GetKeyState` da el estado que corresponde a ese mensaje. Se consulta el código de cada tecla
    /// y no el texto que produce, porque con modificadores el texto cambia (`Shift+1` es `!`).
    pub fn read() -> Self {
        Self::from_state(|key| {
            // SAFETY: solo consulta el estado de una tecla. El bit alto (valor negativo) es «pulsada».
            i32::try_from(key).is_ok_and(|key| unsafe { GetKeyState(key) } < 0)
        })
    }

    fn from_state(is_down: impl Fn(u32) -> bool) -> Self {
        let modifiers = [
            (VK_CONTROL, MOD_CONTROL),
            (VK_MENU, MOD_ALT),
            (VK_SHIFT, MOD_SHIFT),
            (VK_LWIN, MOD_WIN),
            (VK_RWIN, MOD_WIN),
        ]
        .into_iter()
        .filter(|(key, _)| is_down(u32::from(key.0)))
        .fold(0, |all, (_, modifier)| all | modifier.0);
        let key = (0x20..=0x87)
            .filter_map(|key| key_name(key).map(|name| (key, name)))
            .find_map(|(key, name)| is_down(key).then_some(name));
        Self { modifiers, key }
    }

    pub fn is_empty(&self) -> bool {
        self.modifiers == 0 && self.key.is_none()
    }

    /// Los modificadores pulsados, en orden fijo: `Ctrl+Alt`. Vacío si no hay ninguno.
    pub fn modifiers_text(&self) -> String {
        [
            (MOD_CONTROL, "Ctrl"),
            (MOD_ALT, "Alt"),
            (MOD_SHIFT, "Shift"),
            (MOD_WIN, "Win"),
        ]
        .into_iter()
        .filter(|(modifier, _)| self.modifiers & modifier.0 != 0)
        .map(|(_, name)| name)
        .collect::<Vec<_>>()
        .join("+")
    }

    /// El atajo pulsado, en el formato de [`Hotkey::parse`]; `None` si falta la tecla o un
    /// modificador. Solo con Shift se aceptan las teclas de función: `Shift+T` impediría escribir
    /// una T mayúscula en todas las apps.
    pub fn shortcut(&self) -> Option<String> {
        let key = self.key.as_ref()?;
        let is_function_key = key.len() > 1 && key.starts_with('F');
        let enough = if is_function_key {
            self.modifiers != 0
        } else {
            self.modifiers & !MOD_SHIFT.0 != 0
        };
        enough.then(|| format!("{}+{key}", self.modifiers_text()))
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

    fn held(keys: &[u32]) -> HeldKeys {
        HeldKeys::from_state(|key| keys.contains(&key))
    }

    const CTRL: u32 = VK_CONTROL.0 as u32;
    const ALT: u32 = VK_MENU.0 as u32;
    const SHIFT: u32 = VK_SHIFT.0 as u32;
    const RIGHT_WIN: u32 = VK_RWIN.0 as u32;

    #[test]
    fn held_keys_become_a_shortcut() {
        for (keys, expected) in [
            (vec![ALT, u32::from(b'T')], "Alt+T"),
            (vec![SHIFT, ALT, u32::from(b'1')], "Alt+Shift+1"),
            (vec![CTRL, 0x7B], "Ctrl+F12"),
            (vec![SHIFT, 0x87], "Shift+F24"),
            (vec![RIGHT_WIN, 0x20], "Win+Space"),
        ] {
            let shortcut = held(&keys).shortcut();
            assert_eq!(shortcut.as_deref(), Some(expected));
            assert!(Hotkey::parse(expected).is_ok(), "{expected}");
        }
    }

    #[test]
    fn incomplete_combinations_are_not_shortcuts() {
        assert!(held(&[]).is_empty());
        assert_eq!(held(&[SHIFT, CTRL]).modifiers_text(), "Ctrl+Shift");
        let t = u32::from(b'T');
        // La última es Alt+Enter: Enter no es una tecla admitida.
        for keys in [
            vec![],
            vec![CTRL, SHIFT],
            vec![t],
            vec![SHIFT, t],
            vec![ALT, 0x0D],
        ] {
            assert_eq!(held(&keys).shortcut(), None, "{keys:?}");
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
