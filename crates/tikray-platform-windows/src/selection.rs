//! Texto seleccionado en la app que tiene el foco.
//!
//! Primero se pregunta por UI Automation (la API de accesibilidad): no toca el portapapeles ni
//! envía teclas. Si la app no la implementa o no informa selección, se envía Ctrl+C y se restaura
//! el portapapeles. Las funciones bloquean (UI Automation habla con otro proceso): llamarlas fuera
//! del hilo de la UI.
#![allow(unsafe_code)]

use std::fmt;
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::CloseHandle;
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

use crate::clipboard;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    UiAutomation,
    Clipboard,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    pub text: String,
    pub method: Method,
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

/// Lee la selección con UI Automation y, si no hay resultado, con Ctrl+C. `Ok(None)`: no hay
/// texto seleccionado.
pub fn read() -> Result<Option<Selection>, SelectionError> {
    if let Ok(Some(text)) = read_with_ui_automation() {
        return Ok(Some(Selection {
            text,
            method: Method::UiAutomation,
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

/// Selección copiada con Ctrl+C. El portapapeles queda como estaba. En una terminal no hace nada y
/// devuelve `Ok(None)`: allí Ctrl+C interrumpe el programa que corre (por ejemplo, una compilación).
pub fn read_with_clipboard() -> Result<Option<String>, SelectionError> {
    if foreground_is_terminal() {
        return Ok(None);
    }
    wait_modifiers_released(Duration::from_millis(600));

    let snapshot = clipboard::Snapshot::take()?;
    let before = clipboard::sequence_number();
    send_ctrl_c()?;

    // Si nada cambia, la app no tenía selección (o no copia con Ctrl+C).
    let deadline = Instant::now() + Duration::from_millis(400);
    while clipboard::sequence_number() == before {
        if Instant::now() >= deadline {
            return Ok(None);
        }
        thread::sleep(Duration::from_millis(5));
    }
    let text = clipboard::read_text();

    // SetClipboardData exige que el portapapeles tenga dueño: una ventana solo de mensajes.
    // SAFETY: ventana creada y destruida en este hilo.
    unsafe {
        let owner = CreateWindowExW(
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
        )?;
        let restored = snapshot.restore(owner);
        let _ = DestroyWindow(owner);
        restored?;
    }

    Ok(text?.and_then(non_empty))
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

fn foreground_is_terminal() -> bool {
    // SAFETY: consultas de solo lectura sobre la ventana activa y su proceso.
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
