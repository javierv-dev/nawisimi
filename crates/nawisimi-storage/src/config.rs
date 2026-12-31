//! `config.toml`: configuración sin secretos, en `%APPDATA%\nawisimi\`.
//!
//! La lectura es tolerante: un campo con un valor inválido (por ejemplo, un idioma que esta versión
//! no conoce) no impide cargar el resto. Ese campo toma su valor por defecto y el problema se
//! devuelve como [`ConfigWarning`] para que la app lo registre. Este crate no depende de `tracing`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, SystemTime};

use nawisimi_core::Lang;
use nawisimi_core::settings_schema::SettingValue;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use toml::{Table, Value};

use crate::StorageError;
use crate::accounts::{ProviderAccount, ProviderAccounts, account_name};
use crate::paths::app_dir;

const FILE_NAME: &str = "config.toml";

/// Un temporal de `save` con más de esto es de un guardado que no terminó (corte de luz, cierre
/// forzado). Un guardado en curso dura milisegundos, así que no se toca uno reciente.
const STALE_TEMPORARY_AGE: Duration = Duration::from_secs(300);
/// Intentos de renombrar el temporal sobre `config.toml`. En Windows el renombrado falla un
/// instante si un antivirus o el indexador tienen el destino abierto.
const PERSIST_ATTEMPTS: u32 = 3;
const PERSIST_RETRY_DELAY: Duration = Duration::from_millis(50);

const HEADER: &str = "# Configuración de Nawisimi.\n\
# Las API keys no se guardan aquí: están en el Administrador de credenciales de Windows.\n\n";

/// Tamaños de la interfaz que se pueden elegir, en porcentaje. Es la lista del selector de
/// Configuración › General; cualquier otro valor del archivo se descarta.
pub const UI_SCALES: [u32; 4] = [100, 115, 125, 150];
/// Tamaño de la interfaz por defecto: un poco más grande que lo que da Windows, que en 100 % se
/// ve chico (decisión 0010).
pub const DEFAULT_UI_SCALE: u32 = 115;

/// Tamaños del texto que se lee (original y traducciones), en píxeles lógicos. Es la lista del
/// selector de Configuración › General; cualquier otro valor del archivo se descarta.
pub const TEXT_SIZES: [u32; 7] = [12, 13, 14, 16, 18, 20, 24];
pub const DEFAULT_TEXT_SIZE: u32 = 13;

/// Configuración de la app. Las claves del TOML son los nombres de los campos (snake_case).
///
/// Debe haber un único `AppConfig` compartido por toda la app (por ejemplo, detrás de un
/// `Mutex`): cada guardado escribe el archivo completo, así que dos copias que se guardan por
/// separado se pisan los cambios.
#[derive(Clone, PartialEq, Serialize)]
pub struct AppConfig {
    /// Idioma al que se traduce por defecto.
    pub target_lang: Lang,
    /// Destino cuando el texto ya está en `target_lang`. Si es igual a `target_lang` no se usa
    /// (ver [`AppConfig::alternate`]).
    pub alternate_lang: Lang,
    /// Ids de proveedores de traducción activos, en el orden en que se muestran.
    pub enabled_providers: Vec<String>,
    /// Orden de todos los servicios en la configuración, activos o no: así, activar uno no lo
    /// cambia de lugar. Vacío (una config anterior a este ajuste) es «primero los activos».
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub provider_order: Vec<String>,
    /// URL del proxy HTTP, único y global: la app la entrega a los proveedores como `proxy_url`
    /// antes de crearlos. No debe llevar usuario ni clave (este archivo no es un lugar seguro
    /// para ellos): [`load_with_warnings`] avisa si los trae. Cuando se implemente, la clave del
    /// proxy irá en el `SecretStore` (proveedor `proxy`, clave `password`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy: Option<String>,
    pub shortcuts: Shortcuts,
    /// Id del proveedor de voz para "Leer" (`edge-tts`, `windows-speech`).
    pub tts_provider: String,
    pub theme: ThemeMode,
    /// Idioma de la interfaz. `system` lo decide Windows al arrancar.
    pub ui_lang: UiLanguage,
    /// Buscar versiones nuevas al arrancar y descargarlas en segundo plano (se instalan al cerrar
    /// la app). Si falta en el archivo, vale `true`: una config anterior a este ajuste no cambia.
    pub check_updates: bool,
    /// Tamaño de la interfaz, en porcentaje: uno de [`UI_SCALES`]. Se multiplica por la escala de
    /// Windows de cada monitor, así que 115 es «15 % más grande que lo que pide Windows».
    pub ui_scale: u32,
    /// Familia de fuente de la interfaz; `None` es la predeterminada (decisión 0014). No se
    /// comprueba que esté instalada: si falta, Slint usa una de respaldo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_family: Option<String>,
    /// Tamaño del texto original y de las traducciones: uno de [`TEXT_SIZES`]. Se suma a
    /// `ui_scale`, que agranda todo.
    pub text_size: u32,
    /// Motor con el que se reconoce el texto de una captura. Si PaddleOCR no está disponible o
    /// falla, la app usa el OCR de Windows (decisión 0011).
    pub ocr_engine: OcrEngine,
    /// Valores no secretos por proveedor: `[provider_settings.openai-compat]`. Los campos
    /// `Secret` del esquema nunca llegan aquí (ver `secrets::save_settings`).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub provider_settings: BTreeMap<String, BTreeMap<String, ConfigValue>>,
    /// Cuentas por servicio y cuál está en uso (decisión 0016). Los valores de cada cuenta van en
    /// `provider_settings`, bajo su id.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub provider_accounts: BTreeMap<String, ProviderAccounts>,
}

/// A mano: el `proxy` puede llevar usuario y clave, y un valor de proveedor podría ser un secreto
/// pegado a mano en el archivo.
impl fmt::Debug for AppConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AppConfig")
            .field("target_lang", &self.target_lang)
            .field("alternate_lang", &self.alternate_lang)
            .field("enabled_providers", &self.enabled_providers)
            .field("provider_order", &self.provider_order)
            .field("proxy", &self.proxy.as_deref().map(redact_proxy))
            .field("shortcuts", &self.shortcuts)
            .field("tts_provider", &self.tts_provider)
            .field("theme", &self.theme)
            .field("ui_lang", &self.ui_lang)
            .field("check_updates", &self.check_updates)
            .field("ui_scale", &self.ui_scale)
            .field("font_family", &self.font_family)
            .field("text_size", &self.text_size)
            .field("ocr_engine", &self.ocr_engine)
            .field("provider_settings", &self.provider_settings)
            .field("provider_accounts", &self.provider_accounts)
            .finish()
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            target_lang: Lang::Spanish,
            alternate_lang: Lang::English,
            // Un solo servicio de entrada, que funciona sin API key; el usuario suma más desde la
            // configuración para comparar traducciones.
            enabled_providers: vec!["google-web".to_owned()],
            provider_order: Vec::new(),
            proxy: None,
            shortcuts: Shortcuts::default(),
            tts_provider: "edge-tts".to_owned(),
            theme: ThemeMode::System,
            ui_lang: UiLanguage::System,
            check_updates: true,
            ui_scale: DEFAULT_UI_SCALE,
            font_family: None,
            text_size: DEFAULT_TEXT_SIZE,
            ocr_engine: OcrEngine::default(),
            provider_settings: BTreeMap::new(),
            provider_accounts: BTreeMap::new(),
        }
    }
}

impl AppConfig {
    /// Destino alternativo para `TranslateRequest::alternate`; `None` si es igual al principal,
    /// porque ese caso no cambiaría nada.
    pub fn alternate(&self) -> Option<Lang> {
        (self.alternate_lang != self.target_lang).then_some(self.alternate_lang)
    }
}

/// Tema de la interfaz.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    /// Sigue el modo claro u oscuro de Windows.
    #[default]
    System,
    Light,
    Dark,
}

/// Motor de OCR que elige el usuario. El OCR de Windows es el de por defecto y el respaldo de
/// PaddleOCR: ver `docs/decisiones/0011-motor-paddleocr.md`.
///
/// En el `config.toml` se guarda con el id estable del proveedor (`windows-ocr`, `paddle-ocr`), como
/// los demás proveedores. `windows` y `paddle` se leen como alias (así se escribió al principio) y
/// la próxima vez que se guarda la configuración quedan con el id.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum OcrEngine {
    /// `Windows.Media.Ocr`: rápido y sin memoria extra, pero menos preciso con texto de interfaz.
    #[default]
    #[serde(rename = "windows-ocr", alias = "windows")]
    Windows,
    /// PaddleOCR en un proceso aparte: más preciso, más lento y con más memoria mientras trabaja.
    #[serde(rename = "paddle-ocr", alias = "paddle")]
    Paddle,
}

impl OcrEngine {
    /// El id del proveedor de OCR (`OcrProvider::id`): lo que se escribe en el `config.toml`.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Windows => "windows-ocr",
            Self::Paddle => "paddle-ocr",
        }
    }
}

/// Idioma de la interfaz que elige el usuario. Los textos de la app están escritos en español y
/// el inglés es una traducción: ver `docs/decisiones/0008-traducciones-de-la-interfaz.md`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum UiLanguage {
    /// Español si Windows está en español y, si no, inglés. Lo resuelve la app, no este crate.
    #[default]
    #[serde(rename = "system")]
    System,
    #[serde(rename = "es")]
    Spanish,
    #[serde(rename = "en")]
    English,
}

/// Atajos globales, en texto (`"Alt+Shift+T"`). Aquí solo se guardan: la validez la comprueba
/// `nawisimi-platform-windows` al registrarlos. Un texto vacío significa «sin atajo».
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Shortcuts {
    /// Abre la ventana con foco para escribir. Lo escrito se traduce con Enter dentro de ella.
    pub open_window: String,
    pub translate_selection: String,
    /// Elegir una región de la pantalla, extraer su texto (OCR), copiarlo y traducirlo.
    pub ocr_capture: String,
}

impl Default for Shortcuts {
    fn default() -> Self {
        Self {
            open_window: "Alt+T".to_owned(),
            translate_selection: "Alt+Shift+T".to_owned(),
            ocr_capture: "Alt+Shift+O".to_owned(),
        }
    }
}

/// Valor no secreto de un proveedor, tal como se escribe en TOML: texto, número o booleano.
/// Un entero (`max_tokens = 512`) se lee como número.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ConfigValue {
    Toggle(bool),
    Number(f64),
    Text(String),
}

/// A mano: un texto podría ser un secreto que alguien pegó en el archivo.
impl fmt::Debug for ConfigValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Toggle(value) => write!(f, "Toggle({value})"),
            Self::Number(value) => write!(f, "Number({value})"),
            Self::Text(_) => f.write_str("Text(<oculto>)"),
        }
    }
}

impl ConfigValue {
    /// Convierte un valor del esquema. Solo para valores que ya se sabe que no son secretos:
    /// quien llama separa antes los secretos con `SettingsValues::split_secrets`.
    pub(crate) fn from_setting(value: &SettingValue) -> Self {
        match value {
            SettingValue::Text(text) => Self::Text(text.clone()),
            SettingValue::Number(number) => Self::Number(*number),
            SettingValue::Toggle(toggle) => Self::Toggle(*toggle),
        }
    }

    pub(crate) fn to_setting(&self) -> SettingValue {
        match self {
            Self::Text(text) => SettingValue::Text(text.clone()),
            Self::Number(number) => SettingValue::Number(*number),
            Self::Toggle(toggle) => SettingValue::Toggle(*toggle),
        }
    }

    fn from_toml(value: Value) -> Option<Self> {
        match value {
            Value::String(text) => Some(Self::Text(text)),
            Value::Boolean(toggle) => Some(Self::Toggle(toggle)),
            Value::Float(number) => Some(Self::Number(number)),
            // Los números de los esquemas son `f64`; un entero de configuración cabe de sobra.
            Value::Integer(number) => Some(Self::Number(number as f64)),
            Value::Datetime(_) | Value::Array(_) | Value::Table(_) => None,
        }
    }
}

/// Problema que se encontró al leer el archivo y que se resolvió con un valor por defecto.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigWarning {
    /// Ruta de la clave, por ejemplo `shortcuts.ocr_capture`.
    pub key: String,
    pub message: String,
}

impl fmt::Display for ConfigWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "config.toml, «{}»: {}", self.key, self.message)
    }
}

/// Resultado de [`load_with_warnings`].
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedConfig {
    pub config: AppConfig,
    pub warnings: Vec<ConfigWarning>,
}

/// `%APPDATA%\nawisimi\config.toml`.
pub fn default_path() -> Result<PathBuf, StorageError> {
    Ok(app_dir()?.join(FILE_NAME))
}

/// Lee la configuración, descartando los avisos. Si el archivo no existe, devuelve los valores por
/// defecto. Falla si el archivo no es TOML válido: ahí no hay nada que rescatar y la app debe
/// decidir (por ejemplo, respaldarlo y empezar de cero).
pub fn load(path: impl AsRef<Path>) -> Result<AppConfig, StorageError> {
    load_with_warnings(path).map(|loaded| loaded.config)
}

/// Igual que [`load`], pero devuelve también los campos que se reemplazaron por su valor por
/// defecto, para que la app los registre.
pub fn load_with_warnings(path: impl AsRef<Path>) -> Result<LoadedConfig, StorageError> {
    let path = path.as_ref();
    remove_stale_temporaries(path);
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(LoadedConfig {
                config: AppConfig::default(),
                warnings: Vec::new(),
            });
        }
        Err(error) => return Err(StorageError::io(path, error)),
    };
    // El Bloc de notas puede guardar con BOM y el parser de TOML no lo acepta.
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let table: Table = text
        .parse()
        .map_err(|error| StorageError::toml_parse(text, &error))?;
    let mut warnings = Vec::new();
    let config = parse_config(table, &mut warnings);
    Ok(LoadedConfig { config, warnings })
}

/// Guarda de forma atómica: escribe a un archivo temporal en la misma carpeta y lo renombra sobre
/// el destino. Así un corte de luz o un cierre forzado no deja un `config.toml` a medias.
pub fn save(config: &AppConfig, path: impl AsRef<Path>) -> Result<(), StorageError> {
    let path = path.as_ref();
    let text = format!("{HEADER}{}", toml::to_string_pretty(config)?);

    let dir = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    fs::create_dir_all(dir).map_err(|error| StorageError::io(dir, error))?;

    // El temporal va en la misma carpeta porque un renombrado entre volúmenes no es atómico.
    let mut temporary = tempfile::Builder::new()
        .prefix(".config-")
        .suffix(".tmp")
        .tempfile_in(dir)
        .map_err(|error| StorageError::io(dir, error))?;
    temporary
        .write_all(text.as_bytes())
        .and_then(|()| temporary.as_file().sync_all())
        .map_err(|error| StorageError::io(path, error))?;
    // `persist` reemplaza el destino si ya existe. Si falla devuelve el temporal para reintentar;
    // tras el último intento se suelta y se borra.
    let mut attempt = 1;
    loop {
        match temporary.persist(path) {
            Ok(_) => return Ok(()),
            Err(error) if attempt < PERSIST_ATTEMPTS => {
                attempt += 1;
                temporary = error.file;
                thread::sleep(PERSIST_RETRY_DELAY);
            }
            Err(error) => return Err(StorageError::io(path, error.error)),
        }
    }
}

/// Borra los `.config-*.tmp` viejos que dejó un guardado interrumpido junto a `config_path`. Es un
/// intento: cualquier fallo se ignora, porque la limpieza no debe impedir cargar la configuración.
fn remove_stale_temporaries(config_path: &Path) {
    let dir = match config_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !(name.starts_with(".config-") && name.ends_with(".tmp")) {
            continue;
        }
        let is_stale = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| SystemTime::now().duration_since(modified).ok())
            .is_some_and(|age| age >= STALE_TEMPORARY_AGE);
        if is_stale {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Parte de `proxy` antes del `@` del usuario y la clave: `(prefijo, resto)`. `None` si la URL
/// no lleva usuario. El prefijo es el esquema (`http://`), si lo hay.
fn split_proxy_userinfo(proxy: &str) -> Option<(&str, &str)> {
    let authority_start = proxy.find("://").map_or(0, |pos| pos + 3);
    let tail = &proxy[authority_start..];
    let authority_end = tail.find(['/', '?', '#']).unwrap_or(tail.len());
    let at = tail[..authority_end].rfind('@')?;
    Some((&proxy[..authority_start], &tail[at + 1..]))
}

/// El proxy sin usuario ni clave, para mostrarlo en `Debug`.
fn redact_proxy(proxy: &str) -> String {
    match split_proxy_userinfo(proxy) {
        Some((scheme, rest)) => format!("{scheme}***@{rest}"),
        None => proxy.to_owned(),
    }
}

// --- Lectura tolerante ---------------------------------------------------------------------

fn warn(warnings: &mut Vec<ConfigWarning>, key: &str, message: impl Into<String>) {
    warnings.push(ConfigWarning {
        key: key.to_owned(),
        message: message.into(),
    });
}

/// Quita `key` de la tabla y la convierte a `T`. Si no se puede, avisa y devuelve `None`.
fn take<T: DeserializeOwned>(
    table: &mut Table,
    key: &str,
    path: &str,
    warnings: &mut Vec<ConfigWarning>,
) -> Option<T> {
    let value = table.remove(key)?;
    match value.try_into::<T>() {
        Ok(parsed) => Some(parsed),
        Err(_) => {
            // El mensaje de `toml` repite el valor (`unknown variant «x»`), y el valor podría ser
            // un secreto pegado en el campo equivocado: el aviso solo dice que no sirve.
            warn(warnings, path, "valor inválido; se usa el de por defecto");
            None
        }
    }
}

fn warn_unknown_keys(table: Table, prefix: &str, warnings: &mut Vec<ConfigWarning>) {
    for key in table.keys() {
        let path = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        warn(warnings, &path, "clave desconocida; se ignora");
    }
}

fn parse_config(mut table: Table, warnings: &mut Vec<ConfigWarning>) -> AppConfig {
    let defaults = AppConfig::default();

    let target_lang = take(&mut table, "target_lang", "target_lang", warnings);
    let alternate_lang = take(&mut table, "alternate_lang", "alternate_lang", warnings);
    let providers: Option<Vec<String>> = take(
        &mut table,
        "enabled_providers",
        "enabled_providers",
        warnings,
    );
    let provider_order: Option<Vec<String>> =
        take(&mut table, "provider_order", "provider_order", warnings);
    let proxy: Option<String> = take(&mut table, "proxy", "proxy", warnings);
    let tts_provider: Option<String> = take(&mut table, "tts_provider", "tts_provider", warnings);
    let theme: Option<ThemeMode> = take(&mut table, "theme", "theme", warnings);
    let ui_lang: Option<UiLanguage> = take(&mut table, "ui_lang", "ui_lang", warnings);
    let check_updates: Option<bool> = take(&mut table, "check_updates", "check_updates", warnings);
    let ui_scale: Option<u32> = take(&mut table, "ui_scale", "ui_scale", warnings);
    let font_family: Option<String> = take(&mut table, "font_family", "font_family", warnings);
    let text_size: Option<u32> = take(&mut table, "text_size", "text_size", warnings);
    let ocr_engine: Option<OcrEngine> = take(&mut table, "ocr_engine", "ocr_engine", warnings);

    let shortcuts = match table.remove("shortcuts") {
        Some(Value::Table(shortcuts)) => parse_shortcuts(shortcuts, warnings),
        Some(_) => {
            warn(
                warnings,
                "shortcuts",
                "debe ser una tabla; se usan los de por defecto",
            );
            Shortcuts::default()
        }
        None => Shortcuts::default(),
    };

    let provider_settings = match table.remove("provider_settings") {
        Some(Value::Table(providers)) => parse_provider_settings(providers, warnings),
        Some(_) => {
            warn(
                warnings,
                "provider_settings",
                "debe ser una tabla; se ignora",
            );
            BTreeMap::new()
        }
        None => BTreeMap::new(),
    };

    let provider_accounts = match table.remove("provider_accounts") {
        Some(Value::Table(services)) => parse_provider_accounts(services, warnings),
        Some(_) => {
            warn(
                warnings,
                "provider_accounts",
                "debe ser una tabla; se ignora",
            );
            BTreeMap::new()
        }
        None => BTreeMap::new(),
    };

    warn_unknown_keys(table, "", warnings);

    // Un proxy vacío es lo mismo que no tener proxy.
    let proxy = proxy
        .map(|url| url.trim().to_owned())
        .filter(|url| !url.is_empty());
    if proxy
        .as_deref()
        .is_some_and(|url| split_proxy_userinfo(url).is_some())
    {
        warn(
            warnings,
            "proxy",
            "la URL lleva usuario y clave, y este archivo no es un lugar seguro para ellos; \
             quítalos (la clave del proxy irá en el almacén de secretos cuando se implemente)",
        );
    }

    AppConfig {
        target_lang: target_lang.unwrap_or(defaults.target_lang),
        alternate_lang: alternate_lang.unwrap_or(defaults.alternate_lang),
        enabled_providers: providers.map_or(defaults.enabled_providers, |ids| {
            sanitize_provider_ids(ids, "enabled_providers", warnings)
        }),
        provider_order: provider_order.map_or(defaults.provider_order, |ids| {
            sanitize_provider_ids(ids, "provider_order", warnings)
        }),
        proxy,
        shortcuts,
        tts_provider: tts_provider
            .filter(|id| is_valid_provider_id(id))
            .unwrap_or(defaults.tts_provider),
        theme: theme.unwrap_or(defaults.theme),
        ui_lang: ui_lang.unwrap_or(defaults.ui_lang),
        check_updates: check_updates.unwrap_or(defaults.check_updates),
        ui_scale: valid_ui_scale(ui_scale, defaults.ui_scale, warnings),
        font_family: font_family
            .map(|name| name.trim().to_owned())
            .filter(|name| !name.is_empty()),
        text_size: valid_text_size(text_size, defaults.text_size, warnings),
        ocr_engine: ocr_engine.unwrap_or(defaults.ocr_engine),
        provider_settings,
        provider_accounts,
    }
}

/// Un tamaño que no está en [`UI_SCALES`] (por ejemplo, uno que se escribió a mano) vuelve al de
/// por defecto: una escala rara dejaría la interfaz inutilizable. Un valor que ya se descartó por
/// su tipo (`take` avisó) llega aquí como `None` y no vuelve a avisar.
fn valid_ui_scale(value: Option<u32>, default: u32, warnings: &mut Vec<ConfigWarning>) -> u32 {
    match value {
        Some(scale) if UI_SCALES.contains(&scale) => scale,
        Some(_) => {
            warn(
                warnings,
                "ui_scale",
                "debe ser 100, 115, 125 o 150; se usa el de por defecto",
            );
            default
        }
        None => default,
    }
}

/// Igual que [`valid_ui_scale`], para [`TEXT_SIZES`].
fn valid_text_size(value: Option<u32>, default: u32, warnings: &mut Vec<ConfigWarning>) -> u32 {
    match value {
        Some(size) if TEXT_SIZES.contains(&size) => size,
        Some(_) => {
            warn(
                warnings,
                "text_size",
                "debe ser 12, 13, 14, 16, 18, 20 o 24; se usa el de por defecto",
            );
            default
        }
        None => default,
    }
}

fn parse_shortcuts(mut table: Table, warnings: &mut Vec<ConfigWarning>) -> Shortcuts {
    let defaults = Shortcuts::default();
    let mut read = |key: &str, default: String| {
        take::<String>(&mut table, key, &format!("shortcuts.{key}"), warnings)
            .map(|text| text.trim().to_owned())
            .unwrap_or(default)
    };
    let shortcuts = Shortcuts {
        open_window: read("open_window", defaults.open_window),
        translate_selection: read("translate_selection", defaults.translate_selection),
        ocr_capture: read("ocr_capture", defaults.ocr_capture),
    };
    // Atajo que existió hasta H6 (traducir una captura); se descarta sin avisar.
    table.remove("translate_capture");
    warn_unknown_keys(table, "shortcuts", warnings);
    shortcuts
}

/// Un id válido es kebab-case (`openai-compat`): es la clave en el TOML y en el Administrador de
/// credenciales, así que no debe llevar caracteres que compliquen eso.
pub(crate) fn is_valid_provider_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('-')
        && !id.ends_with('-')
        && !id.contains("--")
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn sanitize_provider_ids(
    ids: Vec<String>,
    key: &str,
    warnings: &mut Vec<ConfigWarning>,
) -> Vec<String> {
    let mut clean: Vec<String> = Vec::with_capacity(ids.len());
    for id in ids {
        if !is_valid_provider_id(&id) {
            warn(
                warnings,
                key,
                format!("el id «{id}» no es kebab-case; se ignora"),
            );
        } else if !clean.contains(&id) {
            clean.push(id);
        }
    }
    clean
}

fn parse_provider_settings(
    providers: Table,
    warnings: &mut Vec<ConfigWarning>,
) -> BTreeMap<String, BTreeMap<String, ConfigValue>> {
    let mut result = BTreeMap::new();
    for (id, section) in providers {
        let path = format!("provider_settings.{id}");
        if !is_valid_provider_id(&id) {
            warn(
                warnings,
                &path,
                "el id del proveedor no es kebab-case; se ignora",
            );
            continue;
        }
        let Value::Table(fields) = section else {
            warn(warnings, &path, "debe ser una tabla; se ignora");
            continue;
        };
        let mut values = BTreeMap::new();
        for (key, value) in fields {
            match ConfigValue::from_toml(value) {
                Some(value) => {
                    values.insert(key, value);
                }
                None => warn(
                    warnings,
                    &format!("{path}.{key}"),
                    "solo se admite texto, número o booleano; se ignora",
                ),
            }
        }
        result.insert(id, values);
    }
    result
}

/// Los avisos señalan cada cuenta por su posición y no por su id: el id es un valor del archivo.
fn parse_provider_accounts(
    services: Table,
    warnings: &mut Vec<ConfigWarning>,
) -> BTreeMap<String, ProviderAccounts> {
    let mut result = BTreeMap::new();
    // De todos los servicios: dos cuentas con el mismo id compartirían valores y claves.
    let mut used_ids = BTreeSet::new();
    for (service_id, section) in services {
        let path = format!("provider_accounts.{service_id}");
        if !is_valid_provider_id(&service_id) {
            warn(
                warnings,
                &path,
                "el id del servicio no es kebab-case; se ignora",
            );
            continue;
        }
        let Value::Table(mut section) = section else {
            warn(warnings, &path, "debe ser una tabla; se ignora");
            continue;
        };
        let active: Option<String> =
            take(&mut section, "active", &format!("{path}.active"), warnings);
        let entries = match section.remove("accounts") {
            Some(Value::Array(entries)) => entries,
            Some(_) => {
                warn(
                    warnings,
                    &format!("{path}.accounts"),
                    "debe ser una lista; se ignora",
                );
                Vec::new()
            }
            None => Vec::new(),
        };
        warn_unknown_keys(section, &path, warnings);

        let mut accounts = Vec::new();
        for (index, entry) in entries.into_iter().enumerate() {
            let entry_path = format!("{path}.accounts[{index}]");
            let Some(account) = parse_account(entry, &entry_path, warnings) else {
                continue;
            };
            if used_ids.insert(account.id.clone()) {
                accounts.push(account);
            } else {
                warn(
                    warnings,
                    &format!("{entry_path}.id"),
                    "otra cuenta ya usa este id; se ignora",
                );
            }
        }
        let Some(first) = accounts.first() else {
            warn(warnings, &path, "no tiene cuentas válidas; se ignora");
            continue;
        };
        let active = match active {
            Some(id) if accounts.iter().any(|account| account.id == id) => id,
            Some(_) => {
                warn(
                    warnings,
                    &format!("{path}.active"),
                    "no es ninguna de las cuentas; se usa la primera",
                );
                first.id.clone()
            }
            None => first.id.clone(),
        };
        result.insert(service_id, ProviderAccounts { active, accounts });
    }
    result
}

fn parse_account(
    entry: Value,
    path: &str,
    warnings: &mut Vec<ConfigWarning>,
) -> Option<ProviderAccount> {
    let Value::Table(mut fields) = entry else {
        warn(warnings, path, "debe ser una tabla; se ignora");
        return None;
    };
    let id = match fields.remove("id") {
        Some(Value::String(id)) if is_valid_provider_id(&id) => id,
        _ => {
            warn(
                warnings,
                &format!("{path}.id"),
                "falta el id o no es kebab-case; se ignora la cuenta",
            );
            return None;
        }
    };
    // Un nombre o una plantilla inválidos no descartan la cuenta: su clave quedaría guardada sin
    // forma de borrarla desde la app.
    let mut text = |key: &str| match fields.remove(key) {
        None => None,
        Some(Value::String(text)) => Some(text),
        Some(_) => {
            warn(
                warnings,
                &format!("{path}.{key}"),
                "debe ser texto; se ignora",
            );
            None
        }
    };
    let name = text("name").unwrap_or_default();
    let template = text("template");
    warn_unknown_keys(fields, path, warnings);
    Some(ProviderAccount {
        name: account_name(&id, &name),
        id,
        template,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn sample() -> AppConfig {
        let mut config = AppConfig {
            target_lang: Lang::Japanese,
            alternate_lang: Lang::ChineseTraditional,
            enabled_providers: vec!["deepl".into(), "openai-compat".into()],
            provider_order: vec!["deepl".into(), "google-web".into(), "openai-compat".into()],
            proxy: Some("http://127.0.0.1:7890".into()),
            shortcuts: Shortcuts {
                open_window: "Ctrl+Alt+T".into(),
                translate_selection: "Ctrl+Alt+D".into(),
                ocr_capture: String::new(),
            },
            tts_provider: "windows-speech".into(),
            theme: ThemeMode::Dark,
            ui_lang: UiLanguage::English,
            check_updates: false,
            ui_scale: 150,
            font_family: Some("Georgia".into()),
            text_size: 20,
            ocr_engine: OcrEngine::Paddle,
            provider_settings: BTreeMap::new(),
            provider_accounts: BTreeMap::from([(
                "openai-compat".into(),
                ProviderAccounts {
                    active: "openai-compat".into(),
                    accounts: vec![ProviderAccount {
                        id: "openai-compat".into(),
                        name: "Local".into(),
                        template: None,
                    }],
                },
            )]),
        };
        config.provider_settings.insert(
            "openai-compat".into(),
            BTreeMap::from([
                (
                    "base_url".into(),
                    ConfigValue::Text("http://localhost:1234/v1".into()),
                ),
                ("temperature".into(), ConfigValue::Number(0.3)),
                ("max_tokens".into(), ConfigValue::Number(512.0)),
                ("stream".into(), ConfigValue::Toggle(false)),
            ]),
        );
        config
    }

    #[test]
    fn round_trip_keeps_every_field() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nawisimi").join("config.toml");
        let config = sample();
        save(&config, &path).unwrap();
        let loaded = load_with_warnings(&path).unwrap();
        assert_eq!(loaded.config, config);
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
    }

    #[test]
    fn toml_keys_are_snake_case_and_languages_are_tags() {
        let text = toml::to_string_pretty(&sample()).unwrap();
        assert!(text.contains("target_lang = \"ja\""), "{text}");
        assert!(text.contains("alternate_lang = \"zh-Hant\""), "{text}");
        assert!(text.contains("ui_lang = \"en\""), "{text}");
        assert!(text.contains("check_updates = false"), "{text}");
        assert!(text.contains("ui_scale = 150"), "{text}");
        assert!(text.contains("ocr_engine = \"paddle-ocr\""), "{text}");
        assert!(text.contains("[shortcuts]"), "{text}");
        assert!(text.contains("[provider_settings.openai-compat]"), "{text}");
        assert!(text.contains("stream = false"), "{text}");
    }

    #[test]
    fn missing_file_gives_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let loaded = load_with_warnings(dir.path().join("no-existe.toml")).unwrap();
        assert_eq!(loaded.config, AppConfig::default());
        assert!(loaded.warnings.is_empty());
    }

    #[test]
    fn missing_fields_take_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(
            &path,
            "target_lang = \"fr\"\n[shortcuts]\nopen_window = \"F9\"\n",
        )
        .unwrap();
        let config = load(&path).unwrap();
        assert_eq!(config.target_lang, Lang::French);
        assert_eq!(config.alternate_lang, AppConfig::default().alternate_lang);
        assert_eq!(config.shortcuts.open_window, "F9");
        assert_eq!(
            config.shortcuts.ocr_capture,
            Shortcuts::default().ocr_capture
        );
    }

    #[test]
    fn ui_language_is_system_by_default_and_reads_es_and_en() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        assert_eq!(load(&path).unwrap().ui_lang, UiLanguage::System);
        for (text, expected) in [
            ("system", UiLanguage::System),
            ("es", UiLanguage::Spanish),
            ("en", UiLanguage::English),
        ] {
            fs::write(&path, format!("ui_lang = \"{text}\"\n")).unwrap();
            let loaded = load_with_warnings(&path).unwrap();
            assert_eq!(loaded.config.ui_lang, expected, "{text}");
            assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        }
        // Un archivo sin la clave (versiones anteriores) tampoco avisa.
        fs::write(&path, "target_lang = \"fr\"\n").unwrap();
        let loaded = load_with_warnings(&path).unwrap();
        assert_eq!(loaded.config.ui_lang, UiLanguage::System);
        assert!(loaded.warnings.is_empty());
    }

    #[test]
    fn an_unknown_ui_language_falls_back_to_system_with_a_warning() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        // Otro idioma que esta versión no traduce, y un valor del tipo equivocado.
        for text in ["ui_lang = \"fr\"\n", "ui_lang = 3\n", "ui_lang = \"EN\"\n"] {
            fs::write(&path, format!("target_lang = \"fr\"\n{text}")).unwrap();
            let loaded = load_with_warnings(&path).unwrap();
            assert_eq!(loaded.config.ui_lang, UiLanguage::System, "{text}");
            // Lo demás se carga igual.
            assert_eq!(loaded.config.target_lang, Lang::French);
            let keys: Vec<&str> = loaded.warnings.iter().map(|w| w.key.as_str()).collect();
            assert_eq!(keys, ["ui_lang"], "{text}");
        }
    }

    #[test]
    fn update_check_is_on_by_default_and_can_be_turned_off() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        assert!(AppConfig::default().check_updates);
        // Un archivo de una versión anterior, sin la clave: queda activado y no avisa.
        fs::write(&path, "target_lang = \"fr\"\n").unwrap();
        let loaded = load_with_warnings(&path).unwrap();
        assert!(loaded.config.check_updates);
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);

        fs::write(&path, "check_updates = false\n").unwrap();
        assert!(!load(&path).unwrap().check_updates);

        // Un valor del tipo equivocado cae en el de por defecto, con aviso.
        fs::write(&path, "check_updates = \"no\"\n").unwrap();
        let loaded = load_with_warnings(&path).unwrap();
        assert!(loaded.config.check_updates);
        let keys: Vec<&str> = loaded.warnings.iter().map(|w| w.key.as_str()).collect();
        assert_eq!(keys, ["check_updates"]);
    }

    #[test]
    fn ui_scale_is_115_by_default_and_reads_every_listed_size() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        assert_eq!(AppConfig::default().ui_scale, 115);
        // Un archivo de una versión anterior, sin la clave: queda en 115 y no avisa.
        fs::write(&path, "target_lang = \"fr\"\n").unwrap();
        let loaded = load_with_warnings(&path).unwrap();
        assert_eq!(loaded.config.ui_scale, DEFAULT_UI_SCALE);
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);

        for scale in UI_SCALES {
            fs::write(&path, format!("ui_scale = {scale}\n")).unwrap();
            let loaded = load_with_warnings(&path).unwrap();
            assert_eq!(loaded.config.ui_scale, scale);
            assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        }
    }

    #[test]
    fn an_unlisted_ui_scale_falls_back_to_115_with_a_warning() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        // Fuera de la lista, cero, negativo, decimal, texto y tipo equivocado.
        for text in [
            "ui_scale = 130",
            "ui_scale = 0",
            "ui_scale = 400",
            "ui_scale = -115",
            "ui_scale = 1.15",
            "ui_scale = \"115\"",
            "ui_scale = true",
        ] {
            fs::write(&path, format!("target_lang = \"fr\"\n{text}\n")).unwrap();
            let loaded = load_with_warnings(&path).unwrap();
            assert_eq!(loaded.config.ui_scale, 115, "{text}");
            // Lo demás se carga igual y el aviso es uno solo.
            assert_eq!(loaded.config.target_lang, Lang::French, "{text}");
            let keys: Vec<&str> = loaded.warnings.iter().map(|w| w.key.as_str()).collect();
            assert_eq!(keys, ["ui_scale"], "{text}");
        }
    }

    #[test]
    fn text_size_is_13_by_default_and_only_accepts_listed_sizes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        // Un archivo de una versión anterior, sin la clave: queda en 13 y no avisa.
        fs::write(&path, "target_lang = \"fr\"\n").unwrap();
        let loaded = load_with_warnings(&path).unwrap();
        assert_eq!(loaded.config.text_size, 13);
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);

        for size in TEXT_SIZES {
            fs::write(&path, format!("text_size = {size}\n")).unwrap();
            let loaded = load_with_warnings(&path).unwrap();
            assert_eq!(loaded.config.text_size, size);
            assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        }

        for text in ["0", "15", "400", "-14", "14.5", "\"14\""] {
            fs::write(&path, format!("text_size = {text}\n")).unwrap();
            let loaded = load_with_warnings(&path).unwrap();
            assert_eq!(loaded.config.text_size, DEFAULT_TEXT_SIZE, "{text}");
            let keys: Vec<&str> = loaded.warnings.iter().map(|w| w.key.as_str()).collect();
            assert_eq!(keys, ["text_size"], "{text}");
        }
    }

    #[test]
    fn an_empty_font_family_is_the_default_one_and_is_not_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        for (text, expected) in [("", None), ("  ", None), (" Georgia ", Some("Georgia"))] {
            fs::write(&path, format!("font_family = \"{text}\"\n")).unwrap();
            let loaded = load_with_warnings(&path).unwrap();
            assert_eq!(loaded.config.font_family.as_deref(), expected);
            assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        }
        let text = toml::to_string_pretty(&AppConfig::default()).unwrap();
        assert!(!text.contains("font_family"), "{text}");
    }

    #[test]
    fn ocr_engine_is_windows_by_default_and_reads_both_engines() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        assert_eq!(AppConfig::default().ocr_engine, OcrEngine::Windows);
        // Un archivo de una versión anterior, sin la clave: queda en Windows y no avisa.
        fs::write(&path, "target_lang = \"fr\"\n").unwrap();
        let loaded = load_with_warnings(&path).unwrap();
        assert_eq!(loaded.config.ocr_engine, OcrEngine::Windows);
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);

        for (text, expected) in [
            ("windows-ocr", OcrEngine::Windows),
            ("paddle-ocr", OcrEngine::Paddle),
        ] {
            fs::write(&path, format!("ocr_engine = \"{text}\"\n")).unwrap();
            let loaded = load_with_warnings(&path).unwrap();
            assert_eq!(loaded.config.ocr_engine, expected, "{text}");
            assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        }
    }

    #[test]
    fn the_first_spelling_of_the_ocr_engine_still_loads_and_is_saved_with_the_id() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        for (old, expected) in [
            ("windows", OcrEngine::Windows),
            ("paddle", OcrEngine::Paddle),
        ] {
            fs::write(&path, format!("ocr_engine = \"{old}\"\n")).unwrap();
            let loaded = load_with_warnings(&path).unwrap();
            assert_eq!(loaded.config.ocr_engine, expected, "{old}");
            assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
            // Al guardar, queda con el id estable.
            save(&loaded.config, &path).unwrap();
            let text = fs::read_to_string(&path).unwrap();
            assert!(
                text.contains(&format!("ocr_engine = \"{}\"", expected.id())),
                "{text}"
            );
            assert!(!text.contains(&format!("\"{old}\"")), "{text}");
        }
    }

    #[test]
    fn the_ocr_engine_ids_are_the_provider_ids() {
        assert_eq!(OcrEngine::Windows.id(), "windows-ocr");
        assert_eq!(OcrEngine::Paddle.id(), "paddle-ocr");
        assert!(is_valid_provider_id(OcrEngine::Windows.id()));
        assert!(is_valid_provider_id(OcrEngine::Paddle.id()));
    }

    #[test]
    fn an_unknown_ocr_engine_falls_back_to_windows_with_one_warning() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        // Otro motor que esta versión no conoce, otra capitalización, tipos equivocados y vacío.
        for text in [
            "ocr_engine = \"tesseract\"",
            "ocr_engine = \"Paddle\"",
            "ocr_engine = \"paddle_ocr\"",
            "ocr_engine = \"\"",
            "ocr_engine = 1",
            "ocr_engine = true",
        ] {
            fs::write(&path, format!("target_lang = \"fr\"\n{text}\n")).unwrap();
            let loaded = load_with_warnings(&path).unwrap();
            assert_eq!(loaded.config.ocr_engine, OcrEngine::Windows, "{text}");
            // Lo demás se carga igual y el aviso es uno solo.
            assert_eq!(loaded.config.target_lang, Lang::French, "{text}");
            let keys: Vec<&str> = loaded.warnings.iter().map(|w| w.key.as_str()).collect();
            assert_eq!(keys, ["ocr_engine"], "{text}");
        }
    }

    #[test]
    fn old_translate_capture_shortcut_loads_without_warning() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(
            &path,
            "[shortcuts]\nocr_capture = \"Alt+O\"\ntranslate_capture = \"Alt+Shift+S\"\n",
        )
        .unwrap();
        let loaded = load_with_warnings(&path).unwrap();
        assert_eq!(loaded.config.shortcuts.ocr_capture, "Alt+O");
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
    }

    #[test]
    fn bad_values_do_not_block_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(
            &path,
            r#"
target_lang = "klingon"
alternate_lang = "de"
future_option = true
enabled_providers = ["deepl", "Bad_Id", "deepl", "openai-compat"]
provider_order = ["google-web", "Otro_Id", "deepl", "google-web"]
proxy = "  "

[shortcuts]
open_window = 5
ocr_capture = "Alt+O"
mystery = "x"

[provider_settings.openai-compat]
model = "gpt"
list = [1, 2]
retries = 3

[provider_settings.Bad_Id]
x = 1
"#,
        )
        .unwrap();
        let loaded = load_with_warnings(&path).unwrap();
        let config = loaded.config;
        assert_eq!(config.target_lang, Lang::Spanish);
        assert_eq!(config.alternate_lang, Lang::German);
        assert_eq!(config.enabled_providers, ["deepl", "openai-compat"]);
        assert_eq!(config.provider_order, ["google-web", "deepl"]);
        assert_eq!(config.proxy, None);
        assert_eq!(
            config.shortcuts.open_window,
            Shortcuts::default().open_window
        );
        assert_eq!(config.shortcuts.ocr_capture, "Alt+O");
        let section = &config.provider_settings["openai-compat"];
        assert_eq!(section["model"], ConfigValue::Text("gpt".into()));
        assert_eq!(section["retries"], ConfigValue::Number(3.0));
        assert!(!section.contains_key("list"));
        assert!(!config.provider_settings.contains_key("Bad_Id"));

        let keys: Vec<&str> = loaded.warnings.iter().map(|w| w.key.as_str()).collect();
        for expected in [
            "target_lang",
            "future_option",
            "enabled_providers",
            "provider_order",
            "shortcuts.open_window",
            "shortcuts.mystery",
            "provider_settings.openai-compat.list",
            "provider_settings.Bad_Id",
        ] {
            assert!(
                keys.contains(&expected),
                "falta el aviso de {expected}: {keys:?}"
            );
        }
    }

    #[test]
    fn warnings_do_not_repeat_invalid_values_of_providers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(
            &path,
            "[provider_settings.deepl]\nsecret = [\"sk-12345\"]\n",
        )
        .unwrap();
        let loaded = load_with_warnings(&path).unwrap();
        assert!(!format!("{:?}", loaded.warnings).contains("sk-12345"));
    }

    #[test]
    fn broken_toml_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "target_lang = ").unwrap();
        assert!(matches!(load(&path), Err(StorageError::TomlParse { .. })));
    }

    #[test]
    fn toml_errors_never_repeat_the_file_text() {
        // Cada caso es un archivo roto con un secreto pegado en distintos lugares.
        let cases = [
            "clave = sk-SECRETO-123\n",
            "clave = \"SECRETO-123\n",
            "clave = \"SECRETO-123\"\nclave = \"SECRETO-456\"\n",
            "clave = 'SECRETO-123' otra\n",
            "clave = 1SECRETO\n",
            "\"SECRETO-123\" = \n",
            "[SECRETO-123\n",
            "a.SECRETO = 1\na = 2\n",
            "[provider_settings.deepl]\napi_key = SECRETO-123\n",
            "clave = [\"SECRETO-123\", \n",
            "clave = {SECRETO = 1, SECRETO = 2}\n",
        ];
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        for text in cases {
            fs::write(&path, text).unwrap();
            let error = load(&path).unwrap_err();
            assert!(matches!(error, StorageError::TomlParse { .. }), "{text}");
            let shown = format!("{error} {error:?}");
            assert!(!shown.contains("SECRETO"), "{text} -> {shown}");
        }
    }

    #[test]
    fn toml_errors_report_line_and_column() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "target_lang = \"fr\"\nproxy = \n").unwrap();
        match load(&path).unwrap_err() {
            StorageError::TomlParse { line, column, .. } => {
                assert_eq!(line, 2, "línea");
                assert!(column >= 1, "columna");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn debug_hides_proxy_credentials_and_text_values() {
        let mut config = sample();
        config.proxy = Some("http://pepe:clave-proxy@proxy.local:8080".into());
        config.provider_settings.insert(
            "deepl".into(),
            BTreeMap::from([("base_url".into(), ConfigValue::Text("sk-pegada".into()))]),
        );
        let shown = format!("{config:?} {:?}", ConfigValue::Text("sk-pegada".into()));
        for leaked in ["pepe", "clave-proxy", "sk-pegada"] {
            assert!(!shown.contains(leaked), "{leaked} en {shown}");
        }
        // Lo demás sigue siendo útil para diagnosticar.
        assert!(shown.contains("proxy.local:8080"), "{shown}");
        assert!(shown.contains("Number(0.3)"), "{shown}");
        assert!(!format!("{:?}", AppConfig::default()).contains("***"));
    }

    #[test]
    fn warns_when_the_proxy_carries_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        for proxy in [
            "http://pepe:clave-proxy@proxy.local:8080",
            "pepe:clave-proxy@proxy.local:8080",
            "http://token-en-usuario@proxy.local",
        ] {
            fs::write(&path, format!("proxy = \"{proxy}\"\n")).unwrap();
            let loaded = load_with_warnings(&path).unwrap();
            // El valor se conserva (la app decide) y el aviso no lo repite.
            assert_eq!(loaded.config.proxy.as_deref(), Some(proxy));
            let keys: Vec<&str> = loaded.warnings.iter().map(|w| w.key.as_str()).collect();
            assert_eq!(keys, ["proxy"], "{proxy}");
            let shown = format!("{:?}", loaded.warnings);
            assert!(
                !shown.contains("clave-proxy") && !shown.contains("pepe"),
                "{shown}"
            );
        }
        // Un `@` fuera de la autoridad (en la ruta) no es un usuario.
        fs::write(&path, "proxy = \"http://proxy.local:8080/a@b\"\n").unwrap();
        assert!(load_with_warnings(&path).unwrap().warnings.is_empty());
        fs::write(&path, "proxy = \"http://proxy.local:8080\"\n").unwrap();
        assert!(load_with_warnings(&path).unwrap().warnings.is_empty());
    }

    #[test]
    fn warnings_do_not_repeat_invalid_top_level_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "target_lang = \"sk-SECRETO-123\"\n").unwrap();
        let loaded = load_with_warnings(&path).unwrap();
        assert_eq!(loaded.warnings.len(), 1);
        assert!(!format!("{:?}", loaded.warnings).contains("SECRETO"));
    }

    #[test]
    fn stale_temporaries_are_removed_on_load_but_fresh_ones_stay() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let old = dir.path().join(".config-viejo.tmp");
        let fresh = dir.path().join(".config-reciente.tmp");
        let unrelated = dir.path().join("notas.tmp");
        for file in [&old, &fresh, &unrelated] {
            fs::write(file, "x").unwrap();
        }
        let an_hour_ago = SystemTime::now() - Duration::from_secs(3600);
        fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(an_hour_ago)
            .unwrap();
        fs::File::options()
            .write(true)
            .open(&unrelated)
            .unwrap()
            .set_modified(an_hour_ago)
            .unwrap();

        load(&path).unwrap();
        assert!(!old.exists());
        assert!(fresh.exists());
        assert!(unrelated.exists());
    }

    #[test]
    fn save_retries_when_the_destination_is_briefly_blocked() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        // Un directorio con el nombre del destino bloquea el renombrado hasta que se quita.
        fs::create_dir(&path).unwrap();
        thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(20));
                fs::remove_dir(&path).unwrap();
            });
            save(&sample(), &path).unwrap();
        });
        assert_eq!(load(&path).unwrap(), sample());
    }

    #[test]
    fn accepts_a_utf8_bom() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "\u{feff}target_lang = \"it\"\n").unwrap();
        assert_eq!(load(&path).unwrap().target_lang, Lang::Italian);
    }

    #[test]
    fn save_replaces_the_file_and_leaves_no_temporaries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        save(&AppConfig::default(), &path).unwrap();
        save(&sample(), &path).unwrap();
        assert_eq!(load(&path).unwrap(), sample());
        let names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, ["config.toml"]);
    }

    #[test]
    fn failed_save_keeps_the_previous_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        save(&sample(), &path).unwrap();
        // Un directorio con el nombre del destino hace fallar el renombrado.
        let blocked = dir.path().join("blocked");
        fs::create_dir(&blocked).unwrap();
        assert!(save(&AppConfig::default(), &blocked).is_err());
        assert_eq!(load(&path).unwrap(), sample());
        let leftovers = fs::read_dir(dir.path())
            .unwrap()
            .filter(|entry| {
                entry
                    .as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".tmp")
            })
            .count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn alternate_is_none_when_equal_to_target() {
        let mut config = AppConfig::default();
        assert_eq!(config.alternate(), Some(Lang::English));
        config.alternate_lang = config.target_lang;
        assert_eq!(config.alternate(), None);
    }

    #[test]
    fn provider_id_rules() {
        for ok in ["deepl", "openai-compat", "windows-ocr", "edge-tts2"] {
            assert!(is_valid_provider_id(ok), "{ok}");
        }
        for bad in ["", "-a", "a-", "a--b", "A", "a_b", "a b", "a/b"] {
            assert!(!is_valid_provider_id(bad), "{bad}");
        }
    }

    #[test]
    fn default_path_ends_with_nawisimi_config() {
        if let Ok(path) = default_path() {
            assert!(path.ends_with(Path::new("nawisimi").join("config.toml")));
        }
    }
}
