//! Motor de mentira para las pruebas del adaptador: habla el protocolo de verdad pero no reconoce
//! nada. Se comporta según `mode.txt`, junto a su ejecutable, y anota cada arranque en
//! `starts.log` (y en `overlap.log` si al arrancar seguía vivo un motor anterior). Las pruebas lo
//! copian como `nawisimi-ocr.exe` a una carpeta temporal.
//!
//! Modos: `echo` (por defecto), `exit-after N` (tras N respuestas, el siguiente pedido lo hace
//! terminar sin responder, como un cierre por inactividad que llega justo con un pedido),
//! `no-avx2`, `hang` (no responde a los pedidos), `bad-version`, `runtime-error`, `crash-at-start`
//! (muere sin saludar), `crash-on-request` (saluda y muere al primer pedido), `slow` (responde
//! tras 700 ms), `no-read` (saluda y nunca lee su entrada), `ignore-idle` (no termina por
//! inactividad) y `slow-start`.
#![allow(unsafe_code)]

use std::fs;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use nawisimi_ocr_protocol::{
    EngineError, ErrorCode, Line, PROTOCOL_VERSION, Request, Response, read_request, write_response,
};

/// Si `pid` es otro motor vivo de esta misma instalación. El PID solo no basta: Windows lo reasigna
/// enseguida, y con varias pruebas a la vez puede tocarle a un proceso ajeno. Cada prueba tiene su
/// carpeta, así que la ruta del ejecutable lo distingue.
fn sibling_is_alive(pid: u32) -> bool {
    use windows::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
    use windows::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        WaitForSingleObject,
    };
    // SAFETY: el handle se abre, se consulta y se cierra aquí mismo; el del proceso actual es un
    // valor fijo que no se cierra.
    unsafe {
        let access = PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION;
        let Ok(handle) = OpenProcess(access, false, pid) else {
            return false;
        };
        let alive = WaitForSingleObject(handle, 0) == WAIT_TIMEOUT
            && image_path(handle) == image_path(GetCurrentProcess());
        let _ = CloseHandle(handle);
        alive
    }
}

fn image_path(process: windows::Win32::Foundation::HANDLE) -> Option<String> {
    use windows::Win32::System::Threading::{PROCESS_NAME_WIN32, QueryFullProcessImageNameW};
    let mut buffer = [0u16; 1024];
    let mut len = buffer.len() as u32;
    // SAFETY: el búfer es local y `len` lleva su capacidad.
    unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buffer.as_mut_ptr()),
            &mut len,
        )
    }
    .ok()?;
    Some(String::from_utf16_lossy(&buffer[..len as usize]))
}
/// Anota el arranque y avisa si un motor anterior de la misma carpeta seguía vivo.
fn log_start(dir: &Path) {
    let starts = dir.join("starts.log");
    let previous = fs::read_to_string(&starts).unwrap_or_default();
    if previous
        .lines()
        .filter_map(|line| line.trim().parse::<u32>().ok())
        .any(sibling_is_alive)
        && let Ok(mut log) = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("overlap.log"))
    {
        let _ = writeln!(log, "{}", std::process::id());
    }
    if let Ok(mut log) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&starts)
    {
        let _ = writeln!(log, "{}", std::process::id());
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let idle = args
        .iter()
        .position(|arg| arg == "--idle-ms")
        .and_then(|index| args.get(index + 1))
        .and_then(|value| value.parse::<u64>().ok())
        .map_or(Duration::from_secs(30), Duration::from_millis);
    let dir: PathBuf = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(PathBuf::from))
        .unwrap_or_default();
    let mode = fs::read_to_string(dir.join("mode.txt")).unwrap_or_default();
    let mode = mode.trim();

    log_start(&dir);

    let mut out = BufWriter::new(io::stdout().lock());
    let mut send = |response: Response| write_response(&mut out, &response).is_ok();

    match mode {
        "crash-at-start" => return ExitCode::FAILURE,
        "no-avx2" => {
            send(Response::Error(EngineError::new(
                ErrorCode::NoAvx2,
                "sin AVX2",
            )));
            return ExitCode::FAILURE;
        }
        "slow-start" => thread::sleep(Duration::from_secs(30)),
        _ => {}
    }
    let protocol = if mode == "bad-version" {
        PROTOCOL_VERSION + 1
    } else {
        PROTOCOL_VERSION
    };
    if !send(Response::Hello {
        protocol,
        engine_version: "fake".into(),
    }) {
        return ExitCode::SUCCESS;
    }
    if mode == "no-read" {
        // Nunca lee su entrada: el pedido se queda en la tubería hasta que alguien mata al proceso.
        thread::sleep(Duration::from_secs(60));
        return ExitCode::SUCCESS;
    }

    let exit_after: Option<u32> = mode
        .strip_prefix("exit-after ")
        .and_then(|count| count.trim().parse().ok());
    let idle = if mode == "ignore-idle" {
        Duration::from_secs(3600)
    } else {
        idle
    };

    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut input = io::stdin().lock();
        while let Ok(Some(request)) = read_request(&mut input) {
            if sender.send(request).is_err() {
                break;
            }
        }
    });

    let mut served = 0u32;
    loop {
        match receiver.recv_timeout(idle) {
            Ok(Request::Recognize { width, height, .. }) => {
                if exit_after == Some(served) || mode == "crash-on-request" {
                    return ExitCode::SUCCESS;
                }
                served += 1;
                let response = match mode {
                    "hang" => {
                        thread::sleep(Duration::from_secs(60));
                        continue;
                    }
                    "runtime-error" => {
                        Response::Error(EngineError::new(ErrorCode::Runtime, "boom"))
                    }
                    _ => {
                        if mode == "slow" {
                            thread::sleep(Duration::from_millis(700));
                        }
                        Response::Lines(vec![Line {
                            text: format!("pid {} request {served}", std::process::id()),
                            x: 0,
                            y: 0,
                            width,
                            height,
                        }])
                    }
                };
                if !send(response) {
                    return ExitCode::SUCCESS;
                }
            }
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                return ExitCode::SUCCESS;
            }
        }
    }
}
