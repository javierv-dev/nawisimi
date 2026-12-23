// En release no se abre una consola junto a la app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod hotkeys;
mod i18n;
mod logging;
mod ocr;
mod registry;
mod tray;
mod updates;
mod views;

use std::time::Duration;

use nawisimi_platform_windows::clipboard_watch::ClipboardWatcher;
use nawisimi_platform_windows::single_instance::{Acquired, SingleInstance};

/// Nombre del mutex de instancia única. No cambiarlo: dos versiones con nombres distintos no se
/// detectarían entre sí.
const INSTANCE_NAME: &str = "nawisimi";

/// Componentes de `ui/*.slint`, generados por build.rs.
mod ui {
    // El código generado por Slint usa unwrap y todo!; los lints del workspace son para el nuestro.
    #![allow(clippy::unwrap_used, clippy::todo)]
    slint::include_modules!();
}
use ui::{CaptureOverlay, MainWindow, Notice, TrayIcon};

fn main() -> Result<(), slint::PlatformError> {
    // Antes que todo, incluso que el log: cuando Velopack instala, actualiza o desinstala lanza la
    // app con argumentos especiales, y en esos casos debe hacer su trabajo y terminar aquí.
    updates::init();

    // Después de eso, lo primero: que cualquier fallo de arranque quede en el log. El guardián vive
    // hasta salir: al soltarse vuelca a disco los últimos mensajes.
    let _log_guard = logging::init();
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "nawisimi arrancó");

    // Antes que cualquier otra cosa: una segunda copia no debe ni abrir la ventana. Si la
    // comprobación falla, es mejor arrancar (con riesgo de duplicado) que no abrir la app.
    let mut single_instance = match SingleInstance::acquire(INSTANCE_NAME) {
        Ok(Acquired::First(instance)) => Some(instance),
        Ok(Acquired::AlreadyRunning) => {
            tracing::info!("ya hay otra copia en ejecución; esta termina");
            return Ok(());
        }
        Err(error) => {
            tracing::warn!("no se pudo comprobar si ya hay otra copia: {error}");
            None
        }
    };

    use slint::winit_030::winit::platform::windows::WindowAttributesExtWindows;

    // with_active(false): la primera vez que Slint muestra la ventana no la activa. Desde ahí, mostrar
    // y ocultar lo hace nawisimi-platform-windows, que decide si toma el foco o no.
    let mut backend = slint::BackendSelector::new()
        .backend_name("winit".into())
        .with_winit_window_attributes_hook(|attributes| {
            attributes.with_active(false).with_skip_taskbar(true)
        });
    // Renderizador por software: en la prueba 1 arrancó en 47 ms con 22 MB, contra 280 ms y 140 MB de
    // femtovg (OpenGL), con el mismo resultado visual. NAWISIMI_RENDERER permite comparar otros.
    let renderer = std::env::var("NAWISIMI_RENDERER").unwrap_or_else(|_| "software".into());
    backend = backend.renderer_name(renderer);
    backend.select()?;

    // Red y proveedores corren en tokio; el hilo principal queda para Slint. Dos hilos alcanzan:
    // las tareas pasan casi todo el tiempo esperando la red.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("nawisimi-tokio")
        .enable_all()
        .build()
        .map_err(|error| slint::PlatformError::Other(error.to_string()))?;
    app::init(runtime.handle().clone())
        .map_err(|error| slint::PlatformError::Other(format!("{error:#}")))?;
    // Antes de crear ninguna ventana: cada una toma de aquí su escala (decisión 0010).
    views::scale::set_percent(app::core().config().ui_scale);

    // Respaldo de «traducir selección» en terminales (ver `clipboard_watch`). Vive toda la app; si no
    // arranca, la app sigue sin el respaldo.
    let _clipboard_watcher = match ClipboardWatcher::start() {
        Ok(watcher) => Some(watcher),
        Err(error) => {
            tracing::warn!("no se pudo iniciar el respaldo del portapapeles: {error}");
            None
        }
    };

    let main_window = views::main_window::MainWindowView::new()?;
    // Slint solo acepta el idioma cuando ya existe un componente. Los textos de Rust cambian en
    // el mismo momento; la ventana principal los vuelve a escribir cada vez que se muestra.
    i18n::apply(i18n::resolve(app::core().config().ui_lang));
    let _tray = tray::create(main_window.clone())?;
    let capture = views::capture_overlay::CaptureOverlayView::new(hotkeys::recognize_region)?;
    hotkeys::register(hotkeys::Views {
        main: main_window.clone(),
        capture,
    });

    // Una segunda copia pide por aquí que se muestre la ventana. Va después de registrar las vistas:
    // el aviso se entrega en el hilo de la UI, donde ya existen.
    if let Some(instance) = single_instance.as_mut()
        && let Err(error) = instance.on_activate(hotkeys::open_main_window)
    {
        tracing::warn!("no se pudo registrar la activación desde otra copia: {error}");
    }

    if let Some(delay) = probe_delay() {
        main_window.run_focus_probe(delay);
    }

    // Con el bucle de eventos ya a punto de arrancar: el aviso de una actualización descargada
    // se entrega por él.
    updates::start(&app::core().config());

    let result = slint::run_event_loop_until_quit();
    // El motor de PaddleOCR vive dentro de la carpeta que el actualizador va a reemplazar: se
    // cierra antes de lanzarlo (si algo falla, Windows lo mata igual al terminar este proceso).
    app::core().shutdown();
    // Si se descargó una actualización, el instalador espera a que este proceso termine.
    updates::apply_on_exit();
    tracing::info!("nawisimi salió");
    result
}

/// `--focus-probe <segundos>`: prueba automática del foco (ver `MainWindowView::run_focus_probe`).
fn probe_delay() -> Option<Duration> {
    let args: Vec<String> = std::env::args().collect();
    let index = args.iter().position(|arg| arg == "--focus-probe")?;
    let seconds = args
        .get(index + 1)
        .and_then(|value| value.parse().ok())
        .unwrap_or(2);
    Some(Duration::from_secs(seconds))
}
