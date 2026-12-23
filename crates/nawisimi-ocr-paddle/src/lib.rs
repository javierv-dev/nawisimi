//! PaddleOCR como `OcrProvider`, a través de un proceso aparte (`nawisimi-ocr.exe`). Decisión 0011.
//!
//! El adaptador busca el motor y sus modelos junto a `nawisimi.exe` (o en `NAWISIMI_OCR_DIR`), lo lanza
//! la primera vez que hace falta y lo reutiliza mientras siga vivo. El proceso termina solo
//! cuando pasan `ENGINE_IDLE_TIMEOUT` sin pedidos: ONNX Runtime no devuelve su memoria al sistema
//! mientras el proceso viva, y así vuelve toda. Para que no quede huérfano, el motor está en un
//! Job Object de Windows que lo mata si nawisimi muere, y se lo cierra al salir (`shutdown`).
//!
//! Es un adaptador como los demás: depende de `nawisimi-core` y del formato de los mensajes
//! (`nawisimi-ocr-protocol`), no de otro adaptador ni de ONNX. Quien lo use decide qué hacer si
//! falla; en nawisimi, caer al OCR de Windows (`crates/nawisimi/src/ocr.rs`).
//!
//! Todos los métodos son síncronos y bloquean mientras el motor trabaja (100–650 ms por captura,
//! más unos 300 ms si hay que lanzarlo). `recognize` del trait los corre en `spawn_blocking`, así
//! que debe llamarse dentro de un runtime de tokio.

mod error_mode;
mod files;
mod host;
mod job;
mod session;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use nawisimi_core::ocr::{Bounds, OcrImage, OcrLine, OcrProvider, OcrResult};
use nawisimi_core::{Lang, ProviderError};
use nawisimi_ocr_protocol::{ENGINE_IDLE_TIMEOUT, ErrorCode, Line, MAX_SIDE, image_size_is_valid};

pub use files::{DIR_ENV, EngineFiles, Locator, Missing, locate_in, search_dir};
use host::{Host, directml_present};
use job::Job;
use session::{ExchangeError, Session};

/// Id estable: está guardado en la configuración y el historial.
pub const ID: &str = "paddle-ocr";

/// Los idiomas que reconoce el modelo de alfabeto latino que se instala. Con otros alfabetos
/// (chino, japonés, coreano, ruso, árabe, hindi, tailandés, ucraniano) da basura.
pub const LATIN_LANGS: [Lang; 11] = [
    Lang::Dutch,
    Lang::English,
    Lang::French,
    Lang::German,
    Lang::Indonesian,
    Lang::Italian,
    Lang::Polish,
    Lang::Portuguese,
    Lang::Spanish,
    Lang::Turkish,
    Lang::Vietnamese,
];

/// Cuántas veces seguidas puede fallar el arranque del motor antes de dejarlo en paz un tiempo.
/// Un motor que no arranca (una DLL que falta, una caída nativa) haría esperar a cada captura; tras
/// estos fallos las capturas van directo al OCR de Windows hasta que pase [`START_COOLDOWN`].
pub const START_FAILURES_BEFORE_COOLDOWN: u32 = 2;

/// Cuánto se deja de intentar lanzar el motor tras [`START_FAILURES_BEFORE_COOLDOWN`] fallos de
/// arranque seguidos. Pasado el tiempo se intenta una vez más; si falla, otra pausa.
pub const START_COOLDOWN: Duration = Duration::from_secs(5 * 60);

/// Tiempos del adaptador. Los valores por defecto son los de producción; las pruebas los acortan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timings {
    /// Inactividad tras la que el motor termina solo. Se le pasa por la línea de comandos.
    pub idle: Duration,
    /// Cuánto se espera el saludo de un motor recién lanzado.
    pub start: Duration,
    /// Cuánto se espera un pedido (escribir la imagen y recibir la respuesta) antes de matar al
    /// motor.
    pub request: Duration,
    /// Pausa tras [`START_FAILURES_BEFORE_COOLDOWN`] fallos de arranque seguidos.
    pub cooldown: Duration,
}

impl Default for Timings {
    fn default() -> Self {
        Self {
            idle: ENGINE_IDLE_TIMEOUT,
            start: Duration::from_secs(15),
            request: Duration::from_secs(60),
            cooldown: START_COOLDOWN,
        }
    }
}

impl Timings {
    /// Pasado este tiempo sin usarlo (el 90 % de `idle`: 27 s de 30), el motor está por terminar o
    /// ya terminó: no se lo reutiliza, para no mandarle un pedido justo cuando se cierra.
    fn stale_after(&self) -> Duration {
        self.idle - self.idle / 10
    }
}

/// Por qué PaddleOCR no puede funcionar en esta instalación o este equipo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unavailable {
    /// No está `nawisimi-ocr.exe`.
    EngineMissing,
    /// Falta la carpeta `models\` o alguno de sus archivos.
    ModelsMissing,
    /// El procesador no tiene AVX2.
    NoAvx2,
    /// Windows no tiene `DirectML.dll` (viene con Windows 10 1903 y posteriores): el motor no
    /// arrancaría.
    DirectMlMissing,
}

#[derive(Default)]
struct State {
    session: Option<Session>,
    /// Se crea al lanzar el primer motor y vive tanto como el adaptador.
    job: Option<Job>,
    /// Fallos de arranque seguidos (el motor no saludó, o murió o se colgó en su primer pedido).
    start_failures: u32,
    last_start_failure: Option<Instant>,
}

struct Inner {
    locator: Locator,
    timings: Timings,
    /// Se mantiene tomado mientras el motor trabaja (cientos de milisegundos), así que nada de lo
    /// que corre en el hilo de la UI debe esperarlo.
    state: Mutex<State>,
    /// Una causa permanente (el motor dijo que no hay AVX2): no se vuelve a lanzar en esta sesión.
    /// Va aparte de `state` para que Configuración pueda consultarla sin esperar a un pedido.
    permanent: Mutex<Option<Unavailable>>,
    /// `shutdown` se pidió con un pedido en curso: ese pedido cierra el motor al terminar.
    closing: AtomicBool,
}

/// PaddleOCR. Es barato de clonar: todas las copias comparten el mismo proceso del motor.
#[derive(Clone)]
pub struct PaddleOcr {
    inner: Arc<Inner>,
}

impl Default for PaddleOcr {
    fn default() -> Self {
        Self::new()
    }
}

impl PaddleOcr {
    /// Con el motor junto a `nawisimi.exe` (o en `NAWISIMI_OCR_DIR`) y los tiempos de producción.
    pub fn new() -> Self {
        Self::with(Locator::Default, Timings::default())
    }

    pub fn with(locator: Locator, timings: Timings) -> Self {
        Self {
            inner: Arc::new(Inner {
                locator,
                timings,
                state: Mutex::new(State::default()),
                permanent: Mutex::new(None),
                closing: AtomicBool::new(false),
            }),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.inner
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn permanent(&self) -> Option<Unavailable> {
        *self
            .inner
            .permanent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// `None` si PaddleOCR puede funcionar; si no, por qué no. Solo mira el disco y el procesador:
    /// no lanza nada ni espera a un pedido en curso. Configuración lo usa para avisar al elegir el
    /// motor.
    pub fn unavailable(&self) -> Option<Unavailable> {
        self.permanent()
            .or_else(|| unavailable_reason(&self.inner.locator, &Host::current()))
    }

    /// Cierra el motor ahora (si hay uno) y con él devuelve su memoria. Se llama al salir de la
    /// app y al elegir otro motor de OCR.
    ///
    /// Si hay un pedido en curso no lo espera (cerrar la app no debe esperar a una captura): deja
    /// anotado que se cierre y **ese pedido mata al motor al terminar**. Dos excepciones: si el
    /// pedido en curso se cuelga, el motor muere cuando se agota su tiempo (60 s) o antes, cuando
    /// termina nawisimi (el Job Object); y un pedido que llega justo después de `shutdown` lanza un
    /// motor nuevo.
    pub fn shutdown(&self) {
        self.inner.closing.store(true, Ordering::SeqCst);
        let session = match self.inner.state.try_lock() {
            Ok(mut state) => {
                self.inner.closing.store(false, Ordering::SeqCst);
                state.session.take()
            }
            Err(std::sync::TryLockError::Poisoned(poisoned)) => {
                self.inner.closing.store(false, Ordering::SeqCst);
                poisoned.into_inner().session.take()
            }
            Err(std::sync::TryLockError::WouldBlock) => return,
        };
        // Se mata fuera del candado: matar al proceso espera a que muera.
        drop(session);
    }

    /// Identificador del proceso del motor, si hay uno vivo. Para diagnóstico y pruebas.
    pub fn engine_pid(&self) -> Option<u32> {
        self.state().session.as_ref().map(Session::pid)
    }

    /// Lo mismo que `OcrProvider::recognize`, pero bloqueando el hilo que llama; no usar desde el
    /// hilo de la UI. No necesita un runtime de tokio.
    pub fn recognize_blocking(
        &self,
        image: &OcrImage,
        lang: Option<Lang>,
    ) -> Result<OcrResult, ProviderError> {
        if let Some(lang) = lang
            && !LATIN_LANGS.contains(&lang)
        {
            return Err(ProviderError::UnsupportedLang(lang));
        }
        if !image_size_is_valid(image.width(), image.height()) {
            return Err(ProviderError::ImageTooLarge { max: MAX_SIDE });
        }
        let lines = self.exchange(image)?;
        Ok(OcrResult {
            lines: lines
                .into_iter()
                .map(|line| to_ocr_line(line, image.width(), image.height()))
                .collect(),
            lang: None,
        })
    }

    /// Un pedido al motor. Con el candado tomado lo hace [`Self::run`]; después, si `shutdown` se
    /// pidió mientras tanto, se cierra el motor.
    fn exchange(&self, image: &OcrImage) -> Result<Vec<Line>, ProviderError> {
        let (result, doomed) = {
            let mut state = self.state();
            let result = self.run(&mut state, image);
            let doomed = if self.inner.closing.swap(false, Ordering::SeqCst) {
                state.session.take()
            } else {
                None
            };
            (result, doomed)
        };
        // Se mata fuera del candado.
        drop(doomed);
        result
    }

    /// Reutiliza el motor si está vivo y, si no, lanza otro. Un motor que murió entre dos pedidos
    /// (por ejemplo, se cerró por inactividad justo cuando llegaba este) se reemplaza y el pedido se
    /// repite una vez.
    fn run(&self, state: &mut State, image: &OcrImage) -> Result<Vec<Line>, ProviderError> {
        if let Some(reason) = self.unavailable() {
            return Err(unavailable_error(reason));
        }
        let files = self
            .inner
            .locator
            .locate()
            .map_err(|missing| unavailable_error(missing.into()))?;

        let mut retried = false;
        loop {
            let taken = state.session.take();
            let (mut session, reused) = match taken {
                Some(session) if session.last_used.elapsed() < self.inner.timings.stale_after() => {
                    (session, true)
                }
                // Un motor a punto de cerrarse por inactividad se mata antes de lanzar el nuevo:
                // no deben convivir dos (con 250–460 MB cada uno).
                stale => {
                    drop(stale);
                    (self.start(state, &files)?, false)
                }
            };
            match session.request(image, self.inner.timings.request) {
                Ok(lines) => {
                    state.start_failures = 0;
                    state.last_start_failure = None;
                    session.last_used = Instant::now();
                    state.session = Some(session);
                    return Ok(lines);
                }
                Err(ExchangeError::Lost) if reused && !retried => {
                    retried = true;
                }
                Err(ExchangeError::Engine(error))
                    if matches!(error.code, ErrorCode::Runtime | ErrorCode::BadRequest) =>
                {
                    // El motor sigue sano: solo falló este pedido.
                    session.last_used = Instant::now();
                    state.session = Some(session);
                    return Err(fail(&ExchangeError::Engine(error)));
                }
                Err(error) => {
                    // Un motor recién lanzado que muere o se cuelga en su primer pedido (carga los
                    // modelos con él) cuenta como un fallo de arranque.
                    if !reused && matches!(error, ExchangeError::Lost | ExchangeError::Timeout) {
                        note_start_failure(state);
                    }
                    return Err(fail(&error));
                }
            }
        }
    }

    /// Lanza un motor nuevo. Un AVX2 ausente se recuerda para no volver a intentarlo, y tras
    /// [`START_FAILURES_BEFORE_COOLDOWN`] fallos de arranque seguidos se deja de intentar durante
    /// `Timings::cooldown`.
    fn start(&self, state: &mut State, files: &EngineFiles) -> Result<Session, ProviderError> {
        if state.start_failures >= START_FAILURES_BEFORE_COOLDOWN
            && state
                .last_start_failure
                .is_some_and(|at| at.elapsed() < self.inner.timings.cooldown)
        {
            return Err(ProviderError::System(
                "el motor de PaddleOCR no arrancó; se volverá a intentar en unos minutos".into(),
            ));
        }
        if state.job.is_none() {
            match Job::new() {
                Ok(job) => state.job = Some(job),
                Err(error) => {
                    tracing::warn!(
                        "no se pudo crear el Job Object del motor de PaddleOCR: {error}"
                    );
                }
            }
        }
        let started = Instant::now();
        let session = Session::start(
            files,
            self.inner.timings.idle,
            self.inner.timings.start,
            state.job.as_ref(),
        );
        match session {
            Ok(session) => {
                tracing::info!(
                    ms = started.elapsed().as_millis() as u64,
                    "motor de PaddleOCR iniciado"
                );
                Ok(session)
            }
            Err(error) => {
                if let ExchangeError::Engine(engine) = &error
                    && engine.code == ErrorCode::NoAvx2
                {
                    *self
                        .inner
                        .permanent
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner) = Some(Unavailable::NoAvx2);
                } else {
                    note_start_failure(state);
                }
                Err(fail(&error))
            }
        }
    }
}

/// Anota un fallo de arranque; al llegar al límite avisa en el log que se hace una pausa.
fn note_start_failure(state: &mut State) {
    state.start_failures += 1;
    state.last_start_failure = Some(Instant::now());
    if state.start_failures == START_FAILURES_BEFORE_COOLDOWN {
        tracing::warn!(
            failures = state.start_failures,
            "el motor de PaddleOCR no arranca; se deja de intentar un tiempo"
        );
    }
}

#[async_trait::async_trait]
impl OcrProvider for PaddleOcr {
    fn id(&self) -> &'static str {
        ID
    }

    fn display_name(&self) -> &str {
        "PaddleOCR"
    }

    fn returns_boxes(&self) -> bool {
        true
    }

    fn available_langs(&self) -> Vec<Lang> {
        LATIN_LANGS.to_vec()
    }

    /// Debe llamarse dentro de un runtime de tokio, porque usa `spawn_blocking`. Cancelar
    /// descartando el future no detiene el pedido que ya está en el motor; solo se ignora su
    /// resultado.
    async fn recognize(
        &self,
        image: &OcrImage,
        lang: Option<Lang>,
    ) -> Result<OcrResult, ProviderError> {
        // `spawn_blocking` pide datos propios: la imagen se copia una vez.
        let image = image.clone();
        let provider = self.clone();
        tokio::task::spawn_blocking(move || provider.recognize_blocking(&image, lang))
            .await
            .map_err(|error| ProviderError::System(format!("falló la tarea del OCR: {error}")))?
    }
}

impl From<Missing> for Unavailable {
    fn from(missing: Missing) -> Self {
        match missing {
            Missing::Engine => Self::EngineMissing,
            Missing::Models => Self::ModelsMissing,
        }
    }
}

/// Por qué no se puede usar PaddleOCR, o `None`. Recibe el `Host` para poder probar los casos sin
/// AVX2 o sin DirectML en un equipo que los tiene.
fn unavailable_reason(locator: &Locator, host: &Host) -> Option<Unavailable> {
    if !host.has_avx2 {
        return Some(Unavailable::NoAvx2);
    }
    let files = match locator.locate() {
        Ok(files) => files,
        Err(missing) => return Some(missing.into()),
    };
    let engine_dir = files.exe.parent()?;
    (!directml_present(engine_dir, &host.system_dir)).then_some(Unavailable::DirectMlMissing)
}

// --- De los mensajes del motor a los tipos del núcleo --------------------------------------------

/// Una línea del motor como `OcrLine`. La caja se recorta a la imagen y una caja sin área es `None`.
fn to_ocr_line(line: Line, image_width: u32, image_height: u32) -> OcrLine {
    let x = line.x.min(image_width);
    let y = line.y.min(image_height);
    let width = line.width.min(image_width - x);
    let height = line.height.min(image_height - y);
    OcrLine {
        text: line.text,
        bounds: (width > 0 && height > 0).then_some(Bounds {
            x,
            y,
            width,
            height,
        }),
    }
}

/// Los mensajes están en español para que la interfaz los traduzca con su `.po`.
fn unavailable_error(reason: Unavailable) -> ProviderError {
    match reason {
        Unavailable::EngineMissing | Unavailable::ModelsMissing => ProviderError::System(
            "PaddleOCR no está instalado: faltan nawisimi-ocr.exe o su carpeta models junto a nawisimi.exe"
                .into(),
        ),
        Unavailable::NoAvx2 => {
            ProviderError::System("el procesador no admite AVX2, que PaddleOCR necesita".into())
        }
        Unavailable::DirectMlMissing => ProviderError::System(
            "falta DirectML.dll en Windows (viene con Windows 10 1903 o posterior), y PaddleOCR la necesita"
                .into(),
        ),
    }
}

fn engine_error(code: &ErrorCode, message: &str) -> ProviderError {
    match code {
        ErrorCode::NoAvx2 => unavailable_error(Unavailable::NoAvx2),
        ErrorCode::ModelMissing => unavailable_error(Unavailable::ModelsMissing),
        ErrorCode::Runtime | ErrorCode::BadRequest => {
            ProviderError::System(format!("falló PaddleOCR: {message}"))
        }
    }
}

/// Deja en el log qué falló (sin texto del usuario: solo códigos y detalles técnicos del motor) y
/// devuelve el error para el llamador.
fn fail(error: &ExchangeError) -> ProviderError {
    match error {
        ExchangeError::Lost => tracing::warn!("el motor de PaddleOCR se cerró de golpe"),
        ExchangeError::Timeout => tracing::warn!("el motor de PaddleOCR no respondió a tiempo"),
        ExchangeError::Engine(engine) => {
            tracing::warn!(code = ?engine.code, "el motor de PaddleOCR respondió con un error");
        }
        ExchangeError::WrongVersion(version) => {
            tracing::warn!(
                version,
                "el motor de PaddleOCR habla otra versión del protocolo"
            );
        }
        ExchangeError::Protocol(detail) => {
            tracing::warn!(detail = %detail, "respuesta no válida del motor de PaddleOCR");
        }
        ExchangeError::Spawn(detail) => {
            tracing::warn!(detail = %detail, "no se pudo lanzar el motor de PaddleOCR");
        }
    }
    exchange_error(error)
}

fn exchange_error(error: &ExchangeError) -> ProviderError {
    match error {
        ExchangeError::Lost => {
            ProviderError::System("el motor de PaddleOCR se cerró de forma inesperada".into())
        }
        ExchangeError::Timeout => {
            ProviderError::System("el motor de PaddleOCR no respondió a tiempo".into())
        }
        ExchangeError::Engine(engine) => engine_error(&engine.code, &engine.message),
        ExchangeError::WrongVersion(_) => {
            ProviderError::System("el motor de PaddleOCR es de otra versión".into())
        }
        ExchangeError::Protocol(_) => {
            ProviderError::InvalidResponse("respuesta no válida del motor de PaddleOCR".into())
        }
        ExchangeError::Spawn(detail) => ProviderError::System(format!(
            "no se pudo iniciar el motor de PaddleOCR: {detail}"
        )),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn line(text: &str, x: u32, y: u32, width: u32, height: u32) -> Line {
        Line {
            text: text.into(),
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn a_line_box_inside_the_image_is_kept() {
        let line = to_ocr_line(line("hola", 10, 5, 30, 12), 100, 50);
        assert_eq!(line.text, "hola");
        assert_eq!(
            line.bounds,
            Some(Bounds {
                x: 10,
                y: 5,
                width: 30,
                height: 12
            })
        );
    }

    #[test]
    fn a_line_box_is_clamped_to_the_image_and_an_empty_one_is_none() {
        // Se sale por la derecha y por abajo.
        let clamped = to_ocr_line(line("a", 90, 45, 50, 50), 100, 50);
        assert_eq!(
            clamped.bounds,
            Some(Bounds {
                x: 90,
                y: 45,
                width: 10,
                height: 5
            })
        );
        // Fuera de la imagen o sin área: el texto se conserva, sin caja.
        assert_eq!(to_ocr_line(line("b", 500, 500, 5, 5), 100, 50).bounds, None);
        assert_eq!(to_ocr_line(line("c", 10, 10, 0, 5), 100, 50).bounds, None);
        assert_eq!(to_ocr_line(line("d", 10, 10, 5, 0), 100, 50).bounds, None);
        assert_eq!(to_ocr_line(line("e", 10, 10, 5, 5), 100, 50).text, "e");
    }

    #[test]
    fn the_identity_and_languages_are_stable() {
        let ocr = PaddleOcr::new();
        assert_eq!(ocr.id(), "paddle-ocr");
        assert_eq!(ocr.display_name(), "PaddleOCR");
        assert!(ocr.returns_boxes());
        let langs = ocr.available_langs();
        for lang in [Lang::Spanish, Lang::English, Lang::French, Lang::Vietnamese] {
            assert!(langs.contains(&lang), "{lang}");
        }
        for lang in [
            Lang::Japanese,
            Lang::Russian,
            Lang::Arabic,
            Lang::ChineseSimplified,
        ] {
            assert!(!langs.contains(&lang), "{lang}");
        }
    }

    #[test]
    fn every_error_has_a_spanish_message_and_no_text_from_the_engine_leaks_by_default() {
        let all = [
            unavailable_error(Unavailable::EngineMissing),
            unavailable_error(Unavailable::ModelsMissing),
            unavailable_error(Unavailable::NoAvx2),
            unavailable_error(Unavailable::DirectMlMissing),
            exchange_error(&ExchangeError::Lost),
            exchange_error(&ExchangeError::Timeout),
            exchange_error(&ExchangeError::WrongVersion(9)),
            exchange_error(&ExchangeError::Protocol("x".into())),
            exchange_error(&ExchangeError::Spawn("no encontrado".into())),
        ];
        for error in &all {
            assert!(!error.to_string().is_empty());
        }
        assert!(all[2].to_string().contains("AVX2"));
        assert!(all[3].to_string().contains("DirectML.dll"));
        assert!(all[0].to_string().contains("nawisimi-ocr.exe"));
        // El detalle del motor solo viaja en los errores de ejecución.
        assert_eq!(
            engine_error(&ErrorCode::Runtime, "boom"),
            ProviderError::System("falló PaddleOCR: boom".into())
        );
        assert_eq!(engine_error(&ErrorCode::NoAvx2, "x"), all[2]);
        assert_eq!(engine_error(&ErrorCode::ModelMissing, "x"), all[1]);
    }

    fn install(dir: &std::path::Path) {
        std::fs::write(dir.join("nawisimi-ocr.exe"), b"exe").unwrap();
        std::fs::create_dir_all(dir.join("models")).unwrap();
        for name in nawisimi_ocr_protocol::MODEL_FILES {
            std::fs::write(dir.join("models").join(name), b"x").unwrap();
        }
    }

    #[test]
    fn availability_follows_the_processor_the_files_and_directml() {
        let engine = tempfile::tempdir().unwrap();
        let system = tempfile::tempdir().unwrap();
        let locator = Locator::Fixed(engine.path().to_path_buf());
        let host = |has_avx2| Host {
            has_avx2,
            system_dir: system.path().to_path_buf(),
        };

        // Sin AVX2 manda sobre todo lo demás.
        assert_eq!(
            unavailable_reason(&locator, &host(false)),
            Some(Unavailable::NoAvx2)
        );
        // Después, lo que falta en la instalación.
        assert_eq!(
            unavailable_reason(&locator, &host(true)),
            Some(Unavailable::EngineMissing)
        );
        install(engine.path());
        // Con todo instalado pero sin DirectML.dll en ninguna parte, el motor no arrancaría.
        assert_eq!(
            unavailable_reason(&locator, &host(true)),
            Some(Unavailable::DirectMlMissing)
        );
        // Con la de System32 o con una junto al motor, sí.
        std::fs::write(system.path().join("DirectML.dll"), b"x").unwrap();
        assert_eq!(unavailable_reason(&locator, &host(true)), None);
        std::fs::remove_file(system.path().join("DirectML.dll")).unwrap();
        std::fs::write(engine.path().join("DirectML.dll"), b"x").unwrap();
        assert_eq!(unavailable_reason(&locator, &host(true)), None);
    }

    #[test]
    fn an_engine_that_is_about_to_close_is_not_reused() {
        let timings = Timings::default();
        assert_eq!(timings.stale_after(), Duration::from_secs(27));
        assert!(
            Timings {
                idle: Duration::ZERO,
                ..timings
            }
            .stale_after()
            .is_zero()
        );
    }
}
