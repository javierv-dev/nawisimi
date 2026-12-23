//! El ciclo de vida del proceso del motor, probado con `nawisimi-ocr-fake`: un motor que habla el
//! protocolo de verdad pero no reconoce nada (ver `src/bin/fake_engine.rs`). Cada prueba arma una
//! carpeta temporal con el motor falso como `nawisimi-ocr.exe` y los tres modelos vacíos.
#![allow(clippy::unwrap_used, unsafe_code)]

use std::fs;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use nawisimi_core::ocr::{OcrImage, OcrProvider};
use nawisimi_core::{Lang, ProviderError};
use nawisimi_ocr_paddle::{Locator, PaddleOcr, Timings, Unavailable};
use nawisimi_ocr_protocol::{ENGINE_EXE_NAME, MODEL_FILES, MODELS_DIR_NAME};
use tempfile::TempDir;

const FAKE_ENGINE: &str = env!("CARGO_BIN_EXE_nawisimi-ocr-fake");

/// Una instalación de mentira: el motor falso, los modelos vacíos y el modo en que se comporta.
/// Lleva también una `DirectML.dll` vacía: sin ella el adaptador se niega a lanzar nada, y los
/// equipos de CI pueden no tener la de `System32`.
fn install(mode: &str) -> TempDir {
    // Dentro de `target` y no en la carpeta temporal del sistema: un ejecutable recién copiado ahí
    // hace saltar al antivirus, que lo retiene mientras lo analiza.
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    fs::copy(FAKE_ENGINE, dir.path().join(ENGINE_EXE_NAME)).unwrap();
    fs::write(dir.path().join("DirectML.dll"), b"").unwrap();
    fs::create_dir(dir.path().join(MODELS_DIR_NAME)).unwrap();
    for name in MODEL_FILES {
        fs::write(dir.path().join(MODELS_DIR_NAME).join(name), b"").unwrap();
    }
    set_mode(dir.path(), mode);
    dir
}

fn set_mode(dir: &Path, mode: &str) {
    fs::write(dir.join("mode.txt"), mode).unwrap();
}

/// Cuántas veces se lanzó el motor.
fn starts(dir: &Path) -> usize {
    fs::read_to_string(dir.join("starts.log")).map_or(0, |log| log.lines().count())
}

fn fast() -> Timings {
    Timings {
        idle: Duration::from_secs(30),
        start: Duration::from_secs(10),
        request: Duration::from_secs(10),
        cooldown: Duration::from_secs(300),
    }
}

fn ocr(dir: &TempDir, timings: Timings) -> PaddleOcr {
    PaddleOcr::with(Locator::Fixed(dir.path().to_path_buf()), timings)
}

fn image() -> OcrImage {
    OcrImage::new(40, 20, vec![255; 40 * 20 * 4]).unwrap()
}

/// El motor falso escribe «pid N request M»: devuelve N.
fn pid_of(result: &nawisimi_core::ocr::OcrResult) -> u32 {
    result.lines[0]
        .text
        .split_whitespace()
        .nth(1)
        .and_then(|pid| pid.parse().ok())
        .unwrap()
}

fn process_is_alive(pid: u32) -> bool {
    use windows::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    // SAFETY: el handle se abre, se consulta y se cierra aquí mismo.
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else {
            return false;
        };
        let alive = WaitForSingleObject(handle, 0) == WAIT_TIMEOUT;
        let _ = CloseHandle(handle);
        alive
    }
}

/// Espera a que el proceso muera (matarlo o que termine solo no es instantáneo).
fn wait_until_dead(pid: u32) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if !process_is_alive(pid) {
            return true;
        }
        thread::sleep(Duration::from_millis(25));
    }
    false
}

#[test]
fn recognizes_through_the_engine_and_maps_the_lines() {
    let dir = install("echo");
    let ocr = ocr(&dir, fast());
    let result = ocr.recognize_blocking(&image(), None).unwrap();
    assert_eq!(result.lines.len(), 1);
    assert!(result.lines[0].text.ends_with("request 1"));
    let bounds = result.lines[0].bounds.unwrap();
    assert_eq!(
        (bounds.x, bounds.y, bounds.width, bounds.height),
        (0, 0, 40, 20)
    );
    assert_eq!(starts(dir.path()), 1);
}

#[tokio::test]
async fn recognizes_through_the_async_trait() {
    let dir = install("echo");
    let ocr = ocr(&dir, fast());
    let result = OcrProvider::recognize(&ocr, &image(), Some(Lang::Spanish))
        .await
        .unwrap();
    assert!(result.text().contains("request 1"));
}

#[test]
fn reuses_the_same_process_for_consecutive_requests() {
    let dir = install("echo");
    let ocr = ocr(&dir, fast());
    let first = ocr.recognize_blocking(&image(), None).unwrap();
    let second = ocr.recognize_blocking(&image(), None).unwrap();
    assert_eq!(pid_of(&first), pid_of(&second));
    assert!(second.lines[0].text.ends_with("request 2"));
    assert_eq!(ocr.engine_pid(), Some(pid_of(&first)));
    assert_eq!(starts(dir.path()), 1);
}

#[test]
fn the_engine_ends_by_itself_when_idle_and_the_next_request_starts_a_new_one() {
    let dir = install("echo");
    let timings = Timings {
        idle: Duration::from_millis(400),
        ..fast()
    };
    let ocr = ocr(&dir, timings);
    let first = ocr.recognize_blocking(&image(), None).unwrap();
    let pid = pid_of(&first);
    // Termina sin que nadie se lo pida: así la memoria vuelve al sistema.
    assert!(
        wait_until_dead(pid),
        "el motor no terminó solo tras la inactividad"
    );
    let second = ocr.recognize_blocking(&image(), None).unwrap();
    assert_ne!(pid_of(&second), pid);
    assert!(second.lines[0].text.ends_with("request 1"));
    assert_eq!(starts(dir.path()), 2);
}

#[test]
fn a_request_that_arrives_as_the_engine_closes_is_repeated_on_a_new_one() {
    // El motor responde una vez y al siguiente pedido se va sin contestar: el cierre por
    // inactividad que llega justo con el pedido.
    let dir = install("exit-after 1");
    let ocr = ocr(&dir, fast());
    let first = ocr.recognize_blocking(&image(), None).unwrap();
    let second = ocr.recognize_blocking(&image(), None).unwrap();
    assert_ne!(pid_of(&first), pid_of(&second));
    assert_eq!(starts(dir.path()), 2);
    // El primero ya no está.
    assert!(wait_until_dead(pid_of(&first)));
}

#[test]
fn a_fresh_engine_that_dies_is_not_retried_forever() {
    let dir = install("crash-at-start");
    let ocr = ocr(&dir, fast());
    let error = ocr.recognize_blocking(&image(), None).unwrap_err();
    assert!(
        error.to_string().contains("se cerró de forma inesperada"),
        "{error}"
    );
    assert_eq!(starts(dir.path()), 1);
    // No es una causa permanente: el siguiente pedido lo vuelve a intentar.
    assert!(ocr.recognize_blocking(&image(), None).is_err());
    assert_eq!(starts(dir.path()), 2);
    assert_eq!(ocr.unavailable(), None);
}

#[test]
fn no_avx2_is_reported_once_and_remembered() {
    let dir = install("no-avx2");
    let ocr = ocr(&dir, fast());
    let error = ocr.recognize_blocking(&image(), None).unwrap_err();
    assert!(error.to_string().contains("AVX2"), "{error}");
    assert_eq!(ocr.unavailable(), Some(Unavailable::NoAvx2));
    // Los siguientes pedidos fallan sin lanzar nada.
    let again = ocr.recognize_blocking(&image(), None).unwrap_err();
    assert_eq!(again, error);
    assert_eq!(starts(dir.path()), 1);
}

#[test]
fn a_runtime_error_fails_that_request_and_keeps_the_engine() {
    let dir = install("runtime-error");
    let ocr = ocr(&dir, fast());
    let error = ocr.recognize_blocking(&image(), None).unwrap_err();
    assert_eq!(error, ProviderError::System("falló PaddleOCR: boom".into()));
    let pid = ocr.engine_pid().expect("el motor sigue vivo");
    assert!(ocr.recognize_blocking(&image(), None).is_err());
    assert_eq!(ocr.engine_pid(), Some(pid));
    assert_eq!(starts(dir.path()), 1);
}

#[test]
fn a_silent_engine_times_out_is_killed_and_the_next_request_recovers() {
    let dir = install("hang");
    let timings = Timings {
        request: Duration::from_millis(400),
        ..fast()
    };
    let ocr = ocr(&dir, timings);
    let error = ocr.recognize_blocking(&image(), None).unwrap_err();
    assert!(
        error.to_string().contains("no respondió a tiempo"),
        "{error}"
    );
    assert_eq!(ocr.engine_pid(), None);
    // El motor colgado se mató; con otro que sí responde, todo sigue.
    set_mode(dir.path(), "echo");
    let result = ocr.recognize_blocking(&image(), None).unwrap();
    assert!(result.text().contains("request 1"));
    assert_eq!(starts(dir.path()), 2);
}

#[test]
fn an_engine_of_another_protocol_version_is_refused() {
    let dir = install("bad-version");
    let ocr = ocr(&dir, fast());
    let error = ocr.recognize_blocking(&image(), None).unwrap_err();
    assert!(error.to_string().contains("otra versión"), "{error}");
    assert_eq!(ocr.engine_pid(), None);
}

#[test]
fn missing_files_are_reported_without_launching_anything() {
    let empty = tempfile::tempdir().unwrap();
    let ocr = PaddleOcr::with(Locator::Fixed(empty.path().to_path_buf()), fast());
    assert_eq!(ocr.unavailable(), Some(Unavailable::EngineMissing));
    let error = ocr.recognize_blocking(&image(), None).unwrap_err();
    assert!(error.to_string().contains("nawisimi-ocr.exe"), "{error}");

    // El motor está pero falta un modelo.
    let dir = install("echo");
    fs::remove_file(dir.path().join(MODELS_DIR_NAME).join(MODEL_FILES[1])).unwrap();
    let ocr = ocr_for(&dir);
    assert_eq!(ocr.unavailable(), Some(Unavailable::ModelsMissing));
    assert!(ocr.recognize_blocking(&image(), None).is_err());
    assert_eq!(starts(dir.path()), 0);
    // Al completar la instalación con la app abierta, funciona sin reiniciar.
    fs::write(dir.path().join(MODELS_DIR_NAME).join(MODEL_FILES[1]), b"").unwrap();
    assert_eq!(ocr.unavailable(), None);
    assert!(ocr.recognize_blocking(&image(), None).is_ok());
}

fn ocr_for(dir: &TempDir) -> PaddleOcr {
    ocr(dir, fast())
}

#[test]
fn rejects_unsupported_languages_and_huge_images_without_launching() {
    let dir = install("echo");
    let ocr = ocr(&dir, fast());
    assert_eq!(
        ocr.recognize_blocking(&image(), Some(Lang::Japanese))
            .unwrap_err(),
        ProviderError::UnsupportedLang(Lang::Japanese)
    );
    // Más de 8192 píxeles de lado.
    let wide = OcrImage::new(9000, 1, vec![0; 9000 * 4]).unwrap();
    assert!(matches!(
        ocr.recognize_blocking(&wide, None).unwrap_err(),
        ProviderError::ImageTooLarge { max: 8192 }
    ));
    assert_eq!(starts(dir.path()), 0);
}

#[test]
fn shutdown_kills_the_engine_and_a_later_request_starts_another() {
    let dir = install("echo");
    let ocr = ocr(&dir, fast());
    let pid = pid_of(&ocr.recognize_blocking(&image(), None).unwrap());
    assert!(process_is_alive(pid));
    ocr.shutdown();
    assert_eq!(ocr.engine_pid(), None);
    assert!(wait_until_dead(pid), "shutdown no cerró el motor");
    // Cerrar dos veces no es un problema.
    ocr.shutdown();
    let again = ocr.recognize_blocking(&image(), None).unwrap();
    assert_ne!(pid_of(&again), pid);
}

#[test]
fn dropping_the_adapter_stops_the_engine() {
    let dir = install("echo");
    let ocr = ocr(&dir, fast());
    let pid = pid_of(&ocr.recognize_blocking(&image(), None).unwrap());
    drop(ocr);
    assert!(wait_until_dead(pid), "el motor quedó huérfano");
}

#[test]
fn simultaneous_requests_share_one_engine_one_at_a_time() {
    let dir = install("echo");
    let ocr = ocr(&dir, fast());
    let pids: Vec<u32> = thread::scope(|scope| {
        let handles: Vec<_> = (0..4)
            .map(|_| scope.spawn(|| pid_of(&ocr.recognize_blocking(&image(), None).unwrap())))
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect()
    });
    assert!(pids.windows(2).all(|pair| pair[0] == pair[1]));
    assert_eq!(starts(dir.path()), 1);
}

#[test]
fn a_stale_engine_is_killed_before_the_new_one_starts() {
    // `ignore-idle`: el motor viejo no se cierra solo, así que si el adaptador lo dejara vivo
    // mientras lanza el nuevo, el nuevo lo vería (y anotaría `overlap.log`).
    let dir = install("ignore-idle");
    let timings = Timings {
        idle: Duration::from_millis(300),
        ..fast()
    };
    let ocr = ocr(&dir, timings);
    let first = pid_of(&ocr.recognize_blocking(&image(), None).unwrap());
    thread::sleep(Duration::from_millis(400));
    let second = pid_of(&ocr.recognize_blocking(&image(), None).unwrap());
    assert_ne!(first, second);
    assert_eq!(starts(dir.path()), 2);
    assert!(
        !dir.path().join("overlap.log").exists(),
        "convivieron dos motores"
    );
    assert!(wait_until_dead(first));
}

#[test]
fn two_start_failures_in_a_row_pause_the_attempts_for_a_while() {
    let dir = install("crash-at-start");
    let timings = Timings {
        cooldown: Duration::from_millis(1500),
        ..fast()
    };
    let ocr = ocr(&dir, timings);
    assert!(ocr.recognize_blocking(&image(), None).is_err());
    assert!(ocr.recognize_blocking(&image(), None).is_err());
    assert_eq!(starts(dir.path()), 2);

    // Tercera captura: ya no se lanza nada, y el error lo dice.
    let started = Instant::now();
    let error = ocr.recognize_blocking(&image(), None).unwrap_err();
    assert!(
        started.elapsed() < Duration::from_millis(500),
        "no debe esperar"
    );
    assert!(error.to_string().contains("no arrancó"), "{error}");
    assert_eq!(starts(dir.path()), 2);

    // Pasada la pausa se intenta de nuevo; con un motor sano, todo vuelve a funcionar.
    thread::sleep(Duration::from_millis(1600));
    set_mode(dir.path(), "echo");
    let result = ocr.recognize_blocking(&image(), None).unwrap();
    assert!(result.text().contains("request 1"));
    assert_eq!(starts(dir.path()), 3);
    // Y el contador volvió a cero: dos caídas más son necesarias para otra pausa.
    set_mode(dir.path(), "crash-at-start");
    ocr.shutdown();
    assert!(ocr.recognize_blocking(&image(), None).is_err());
    assert_eq!(starts(dir.path()), 4);
}

#[test]
fn an_engine_that_dies_on_its_first_request_also_counts_as_a_start_failure() {
    let dir = install("crash-on-request");
    let ocr = ocr(&dir, fast());
    assert!(ocr.recognize_blocking(&image(), None).is_err());
    assert!(ocr.recognize_blocking(&image(), None).is_err());
    assert_eq!(starts(dir.path()), 2);
    let error = ocr.recognize_blocking(&image(), None).unwrap_err();
    assert!(error.to_string().contains("no arrancó"), "{error}");
    assert_eq!(starts(dir.path()), 2);
}

#[test]
fn a_slow_request_is_not_a_start_failure() {
    // Una respuesta lenta de un motor sano no pausa nada: solo los fallos de arranque cuentan.
    let dir = install("slow");
    let ocr = ocr(&dir, fast());
    for _ in 0..3 {
        assert!(ocr.recognize_blocking(&image(), None).is_ok());
    }
    assert_eq!(starts(dir.path()), 1);
}

#[test]
fn shutdown_does_not_wait_for_a_request_in_progress_and_that_request_closes_the_engine() {
    let dir = install("slow");
    let ocr = ocr(&dir, fast());
    // Un primer pedido para tener el motor vivo y saber su proceso.
    let pid = pid_of(&ocr.recognize_blocking(&image(), None).unwrap());

    thread::scope(|scope| {
        let busy = scope.spawn(|| ocr.recognize_blocking(&image(), None));
        thread::sleep(Duration::from_millis(250));
        // El pedido sigue en curso (el motor tarda 700 ms): `shutdown` no espera.
        let started = Instant::now();
        ocr.shutdown();
        assert!(
            started.elapsed() < Duration::from_millis(200),
            "shutdown esperó"
        );
        assert!(
            process_is_alive(pid),
            "el motor no debe morir a mitad del pedido"
        );
        // El pedido en curso termina bien…
        assert!(busy.join().unwrap().is_ok());
    });
    // …y al terminar cierra el motor.
    assert_eq!(ocr.engine_pid(), None);
    assert!(wait_until_dead(pid), "el pedido en curso no cerró el motor");
    // Un pedido posterior lo lanza otra vez, y la señal de cierre no se queda pendiente.
    let again = ocr.recognize_blocking(&image(), None).unwrap();
    assert_ne!(pid_of(&again), pid);
    assert!(ocr.engine_pid().is_some());
}

#[test]
fn an_engine_that_never_reads_its_input_times_out_instead_of_blocking_the_write() {
    let dir = install("no-read");
    let timings = Timings {
        request: Duration::from_millis(600),
        ..fast()
    };
    let ocr = ocr(&dir, timings);
    // 8 MB: no caben en la tubería, así que la escritura se queda esperando.
    let big = OcrImage::new(2000, 1000, vec![0; 2000 * 1000 * 4]).unwrap();
    let started = Instant::now();
    let error = ocr.recognize_blocking(&big, None).unwrap_err();
    assert!(
        error.to_string().contains("no respondió a tiempo"),
        "{error}"
    );
    // El motor falso duerme 60 s: si la escritura no tuviera tiempo límite, esto tardaría eso. El
    // margen es amplio porque lanzar procesos tarda segundos con otras pruebas corriendo a la vez.
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "tardó {:?}",
        started.elapsed()
    );
    assert_eq!(ocr.engine_pid(), None);
}
