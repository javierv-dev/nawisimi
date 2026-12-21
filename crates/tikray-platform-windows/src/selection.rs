//! Texto seleccionado en la app que tiene el foco.
//!
//! Primero se pregunta por UI Automation (la API de accesibilidad): no toca el portapapeles ni
//! envía teclas. Si la app no la implementa o no informa selección, se envía Ctrl+C y se restaura
//! el portapapeles. En una terminal no se envía Ctrl+C (interrumpiría el programa): se usa el texto
//! del portapapeles si cambió hace poco (ver `clipboard_watch`). Las funciones bloquean (UI Automation habla con otro proceso): llamarlas fuera
//! del hilo de la UI.
#![allow(unsafe_code)]

use std::fmt;
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomation2, IUIAutomationTextPattern, UIA_TextPatternId,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_C, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId,
    HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE,
};
use windows::core::{Interface, PWSTR, w};

use crate::{clipboard, clipboard_watch};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    UiAutomation,
    Clipboard,
    /// Terminal sin selección visible: se tomó el texto que el portapapeles recibió hace `age`.
    RecentClipboard {
        age: Duration,
    },
}

#[derive(Clone, PartialEq, Eq)]
pub struct Selection {
    pub text: String,
    pub method: Method,
}

/// Muestra el largo y no el texto: lo que el usuario selecciona no debe acabar en un log por un
/// `{:?}` descuidado.
impl fmt::Debug for Selection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Selection")
            .field("chars", &self.text.chars().count())
            .field("method", &self.method)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionError(String);

impl fmt::Display for SelectionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "no se pudo leer la selección: {}", self.0)
    }
}

impl std::error::Error for SelectionError {}

impl From<windows::core::Error> for SelectionError {
    fn from(error: windows::core::Error) -> Self {
        Self(error.message())
    }
}

/// Lee la selección con UI Automation y, si no hay resultado, con Ctrl+C; en una terminal, con el
/// portapapeles si cambió hace poco. `Ok(None)`: no hay texto seleccionado.
pub fn read() -> Result<Option<Selection>, SelectionError> {
    if let Ok(Some(text)) = read_with_ui_automation() {
        return Ok(Some(Selection {
            text,
            method: Method::UiAutomation,
        }));
    }
    if foreground_is_terminal() {
        return Ok(read_recent_clipboard()?.map(|(text, age)| Selection {
            text,
            method: Method::RecentClipboard { age },
        }));
    }
    Ok(read_with_clipboard()?.map(|text| Selection {
        text,
        method: Method::Clipboard,
    }))
}

/// Selección según UI Automation. `Ok(None)` si el control con foco no informa texto seleccionado.
pub fn read_with_ui_automation() -> Result<Option<String>, SelectionError> {
    let _com = ComGuard::init()?;
    // SAFETY: COM está inicializado en este hilo por `_com`; las interfaces se sueltan antes.
    unsafe {
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
        // Una app colgada no debe colgar a tikray.
        if let Ok(automation) = automation.cast::<IUIAutomation2>() {
            let _ = automation.SetConnectionTimeout(1000);
            let _ = automation.SetTransactionTimeout(1000);
        }
        let focused = automation.GetFocusedElement()?;
        let Ok(pattern) =
            focused.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
        else {
            return Ok(None);
        };
        let ranges = pattern.GetSelection()?;
        let mut parts = Vec::new();
        for index in 0..ranges.Length()? {
            let text = String::from_utf16_lossy(&ranges.GetElement(index)?.GetText(-1)?);
            if !text.is_empty() {
                parts.push(text);
            }
        }
        Ok(non_empty(parts.join("\n")))
    }
}

/// Plazo para que la app copie tras Ctrl+C. Las apps lentas (Electron, Office con documentos
/// grandes) pueden tardar más de medio segundo; si no llegan, se informa "sin texto".
const COPY_TIMEOUT: Duration = Duration::from_millis(1000);

/// Solo una lectura con Ctrl+C a la vez. Con dos en paralelo (dos pulsaciones seguidas de
/// Alt+Shift+T), la segunda tomaría como "original" la selección que acaba de copiar la primera y
/// la dejaría en el portapapeles del usuario. La segunda espera en vez de descartarse: la
/// primera termina en poco más de un segundo y así la pulsación igual da su resultado.
static CLIPBOARD_READ: Mutex<()> = Mutex::new(());

/// Selección copiada con Ctrl+C. El portapapeles queda como estaba. En una terminal no hace nada y
/// devuelve `Ok(None)`: allí Ctrl+C interrumpe el programa que corre (por ejemplo, una compilación).
pub fn read_with_clipboard() -> Result<Option<String>, SelectionError> {
    // Un pánico de otra lectura no invalida nada: el candado solo ordena el acceso.
    let _only_one = CLIPBOARD_READ
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if foreground_is_terminal() {
        return Ok(None);
    }
    wait_modifiers_released(Duration::from_millis(600));

    // SetClipboardData exige que el portapapeles tenga dueño. Se crea antes de tocar nada: si
    // falla, el portapapeles del usuario sigue intacto (después de Ctrl+C ya no habría vuelta).
    let owner = OwnerWindow::create()?;
    let snapshot = clipboard::Snapshot::take()?;
    let before = clipboard::sequence_number();
    send_ctrl_c()?;

    // Si nada cambia, la app no tenía selección (o no copia con Ctrl+C).
    let deadline = Instant::now() + COPY_TIMEOUT;
    while clipboard::sequence_number() == before && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    // Se vuelve a mirar tras el plazo: si la app copió justo al final, el portapapeles ya no es el
    // original y hay que restaurarlo igual.
    if clipboard::sequence_number() == before {
        return Ok(None);
    }
    let text = clipboard::read_text();
    let restored = snapshot.restore(owner.0);
    finish_read(text, restored)
}

/// Texto del portapapeles y hace cuánto se copió, si fue dentro de la ventana de
/// `clipboard_watch` y no lo dejó tikray ni lo marcó su dueña como secreto (gestores de
/// contraseñas). No toca el contenido ni envía teclas: es el respaldo para terminales.
pub fn read_recent_clipboard() -> Result<Option<(String, Duration)>, SelectionError> {
    // Mismo candado que Ctrl+C: durante esa lectura el portapapeles tiene la selección de otra app.
    let _only_one = CLIPBOARD_READ
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(age) = clipboard_watch::recent_change() else {
        return Ok(None);
    };
    if clipboard::is_excluded_from_history() {
        return Ok(None);
    }
    let before = clipboard::sequence_number();
    let text = clipboard::read_text()?;
    // Si cambió mientras se leía (por ejemplo, tikray copiando el OCR), no se sabe de quién es.
    if clipboard::sequence_number() != before {
        return Ok(None);
    }
    Ok(text
        .and_then(non_empty)
        .filter(|text| plausible_selection(text))
        .map(|text| (text, age)))
}

/// Tope de lo que se toma del portapapeles sin que el usuario lo haya visto: se envía a un
/// servicio externo apenas se pulsa el atajo. Una selección en la terminal rara vez pasa de esto;
/// un contenido mayor probablemente se copió para otra cosa.
const MAX_RECENT_CHARS: usize = 20_000;

fn plausible_selection(text: &str) -> bool {
    text.chars().nth(MAX_RECENT_CHARS).is_none()
}

/// Une la lectura con el resultado de restaurar el portapapeles. Si restaurar falla, el texto ya
/// leído se devuelve igual (la traducción no depende de eso) y el fallo se informa por consola sin
/// el contenido.
fn finish_read(
    text: Result<Option<String>, windows::core::Error>,
    restored: Result<(), windows::core::Error>,
) -> Result<Option<String>, SelectionError> {
    if let Err(error) = restored {
        eprintln!(
            "[selección] no se pudo restaurar el portapapeles: {}",
            error.message()
        );
    }
    Ok(text?.and_then(non_empty))
}

/// Ventana invisible, solo de mensajes, que hace de dueña del portapapeles al restaurarlo. Se
/// destruye al salir del alcance.
struct OwnerWindow(HWND);

impl OwnerWindow {
    fn create() -> Result<Self, SelectionError> {
        // SAFETY: la clase "STATIC" es del sistema; HWND_MESSAGE crea una ventana sin pantalla. Se
        // destruye en `Drop`, que corre en este mismo hilo (la ventana pertenece a quien la creó).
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
        }?;
        Ok(Self(window))
    }
}

impl Drop for OwnerWindow {
    fn drop(&mut self) {
        // SAFETY: el HWND se creó en `create` y se destruye una sola vez.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

/// Clases de ventana de terminales: Windows Terminal, la consola clásica, mintty (Git Bash) y ConEmu.
const TERMINAL_CLASSES: [&str; 4] = [
    "CASCADIA_HOSTING_WINDOW_CLASS",
    "ConsoleWindowClass",
    "mintty",
    "VirtualConsoleClass",
];
/// Terminales cuya clase de ventana es genérica: se reconocen por el ejecutable.
const TERMINAL_EXES: [&str; 5] = [
    "wezterm-gui.exe",
    "alacritty.exe",
    "tabby.exe",
    "hyper.exe",
    "warp.exe",
];

/// Si la ventana con el foco es una terminal.
pub fn foreground_is_terminal() -> bool {
    // SAFETY: consultas de solo lectura sobre la ventana activa y su proceso. Los búferes son
    // locales y las APIs escriben como máximo su longitud; sin ventana activa (HWND nulo) las
    // llamadas fallan sin efectos, y el handle del proceso se cierra antes de salir.
    unsafe {
        let window = GetForegroundWindow();
        let mut class = [0u16; 128];
        let length = GetClassNameW(window, &mut class);
        let class = String::from_utf16_lossy(&class[..length.max(0) as usize]);
        if TERMINAL_CLASSES.contains(&class.as_str()) {
            return true;
        }

        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut path = [0u16; 1024];
        let mut size = path.len() as u32;
        let queried = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut size,
        );
        let _ = CloseHandle(process);
        if queried.is_err() {
            return false;
        }
        let path = String::from_utf16_lossy(&path[..size as usize]).to_ascii_lowercase();
        TERMINAL_EXES
            .iter()
            .any(|exe| path.ends_with(&format!("\\{exe}")))
    }
}

fn non_empty(text: String) -> Option<String> {
    (!text.trim().is_empty()).then_some(text)
}

/// El atajo que dispara la lectura suele tener modificadores (Alt+Shift+T). Si siguen pulsados,
/// Ctrl+C llegaría como Ctrl+Alt+Shift+C.
fn wait_modifiers_released(timeout: Duration) {
    let deadline = Instant::now() + timeout;
    let modifiers = [VK_MENU, VK_SHIFT, VK_CONTROL, VK_LWIN, VK_RWIN];
    // SAFETY: GetAsyncKeyState solo consulta el estado del teclado.
    while modifiers
        .iter()
        .any(|key| unsafe { GetAsyncKeyState(i32::from(key.0)) } < 0)
    {
        if Instant::now() >= deadline {
            return;
        }
        thread::sleep(Duration::from_millis(5));
    }
}

fn send_ctrl_c() -> Result<(), SelectionError> {
    let inputs = [
        key(VK_CONTROL, false),
        key(VK_C, false),
        key(VK_C, true),
        key(VK_CONTROL, true),
    ];
    // SAFETY: `inputs` es un arreglo válido de INPUT de teclado.
    let sent = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
    if sent as usize == inputs.len() {
        Ok(())
    } else {
        Err(SelectionError("Windows bloqueó el envío de Ctrl+C".into()))
    }
}

fn key(code: VIRTUAL_KEY, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: code,
                wScan: 0,
                dwFlags: if up {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// COM inicializado en el hilo actual mientras exista.
struct ComGuard;

impl ComGuard {
    fn init() -> Result<Self, SelectionError> {
        // SAFETY: se empareja con CoUninitialize en Drop, en el mismo hilo.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
        Ok(Self)
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        // SAFETY: CoInitializeEx tuvo éxito en `init`.
        unsafe { CoUninitialize() };
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use windows::core::HRESULT;

    use super::*;

    fn failure() -> windows::core::Error {
        windows::core::Error::from_hresult(HRESULT(-2_147_467_259)) // E_FAIL
    }

    #[test]
    fn debug_shows_the_length_and_not_the_text() {
        let selection = Selection {
            text: "contraseña secreta".into(),
            method: Method::Clipboard,
        };
        let shown = format!("{selection:?}");
        assert!(!shown.contains("secreta"), "{shown}");
        assert!(
            shown.contains("chars: 18") && shown.contains("Clipboard"),
            "{shown}"
        );
    }

    #[test]
    fn the_text_survives_a_failed_restore() {
        let text = finish_read(Ok(Some("hola".into())), Err(failure())).unwrap();
        assert_eq!(text.as_deref(), Some("hola"));
        assert_eq!(
            finish_read(Ok(Some("hola".into())), Ok(()))
                .unwrap()
                .as_deref(),
            Some("hola")
        );
    }

    #[test]
    fn blank_text_and_read_errors_are_reported_as_before() {
        assert_eq!(finish_read(Ok(Some(" \n".into())), Ok(())).unwrap(), None);
        assert_eq!(finish_read(Ok(None), Err(failure())).unwrap(), None);
        assert!(finish_read(Err(failure()), Ok(())).is_err());
    }

    #[test]
    fn huge_clipboard_text_is_not_a_selection() {
        assert!(super::plausible_selection(
            &"a".repeat(super::MAX_RECENT_CHARS)
        ));
        assert!(!super::plausible_selection(
            &"a".repeat(super::MAX_RECENT_CHARS + 1)
        ));
    }
}
