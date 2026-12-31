//! Ventana de configuración: General, Servicios y Atajos. Lo propio de las cuentas del servicio
//! compatible con OpenAI está en [`accounts`].
//!
//! Cada sección se guarda por separado con su botón «Guardar». Las excepciones son las acciones de
//! cada servicio (activar, desactivar y ordenar), que se aplican al instante porque no tienen nada
//! que validar. Las ediciones sin guardar se pierden al cerrar la ventana.
//!
//! Las API keys nunca se muestran: el campo de un secreto queda vacío y solo indica si ya hay una
//! guardada. Ningún mensaje ni registro incluye valores del formulario.

mod accounts;

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::sync::OnceLock;

use nawisimi_core::Lang;
use nawisimi_core::settings_schema::{FieldKind, SettingValue, SettingsSchema, SettingsValues};
use nawisimi_core::{ProviderDescriptor, TranslateProvider};
use nawisimi_ocr_paddle::Unavailable;
use nawisimi_platform_windows::hotkeys::{HeldKeys, Hotkey};
use nawisimi_platform_windows::package::is_packaged;
use nawisimi_platform_windows::{autostart, fonts};
use nawisimi_storage::{
    AppConfig, DEFAULT_TEXT_SIZE, DEFAULT_UI_SCALE, OcrEngine, Shortcuts, TEXT_SIZES, ThemeMode,
    UI_SCALES, UiLanguage,
};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use super::langs::{lang_name, lang_position, langs_in_order};
use crate::app;
use crate::i18n::{self, UiLang, tr, tr_args};
use crate::registry;
use crate::ui::{AccountRow, FormFieldKind, FormFieldRow, ServiceRow, SettingsWindow, ShortcutRow};

/// Servicios sin API oficial: la interfaz avisa que pueden dejar de funcionar.
const UNOFFICIAL_SERVICES: [&str; 2] = ["google-web", "microsoft-edge"];

/// Los temas, en el orden del selector (ver [`theme_names`]).
const THEMES: [ThemeMode; 3] = [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark];

fn theme_names() -> [String; 3] {
    [tr("Sistema"), tr("Claro"), tr("Oscuro")]
}

/// Los idiomas de la interfaz, en el orden del selector de `settings-window.slint`.
const UI_LANGUAGES: [UiLanguage; 3] =
    [UiLanguage::System, UiLanguage::Spanish, UiLanguage::English];

/// Posición de `percent` en el selector «Tamaño de la interfaz» (el orden de [`UI_SCALES`]). Un
/// porcentaje que no está en la lista cae en el de por defecto.
fn ui_scale_index(percent: u32) -> i32 {
    UI_SCALES
        .iter()
        .position(|candidate| *candidate == percent)
        .or_else(|| UI_SCALES.iter().position(|d| *d == DEFAULT_UI_SCALE))
        .and_then(|index| i32::try_from(index).ok())
        .unwrap_or(0)
}

/// Porcentaje que corresponde a la posición del selector; una posición inválida da el de por
/// defecto.
fn ui_scale_at(index: i32) -> u32 {
    usize::try_from(index)
        .ok()
        .and_then(|index| UI_SCALES.get(index))
        .copied()
        .unwrap_or(DEFAULT_UI_SCALE)
}

/// Posición de `size` en el selector «Tamaño del texto» (el orden de [`TEXT_SIZES`]).
fn text_size_index(size: u32) -> i32 {
    TEXT_SIZES
        .iter()
        .position(|candidate| *candidate == size)
        .or_else(|| TEXT_SIZES.iter().position(|d| *d == DEFAULT_TEXT_SIZE))
        .and_then(|index| i32::try_from(index).ok())
        .unwrap_or(0)
}

/// Tamaño que corresponde a la posición del selector; una posición inválida da el de por defecto.
fn text_size_at(index: i32) -> u32 {
    usize::try_from(index)
        .ok()
        .and_then(|index| TEXT_SIZES.get(index))
        .copied()
        .unwrap_or(DEFAULT_TEXT_SIZE)
}

/// Fuentes instaladas; vacío si no se pudieron leer. Se leen una vez por ejecución: Slint tampoco
/// ve las que se instalan con la app abierta.
fn font_families() -> &'static [String] {
    static FAMILIES: OnceLock<Vec<String>> = OnceLock::new();
    FAMILIES.get_or_init(|| {
        fonts::installed_families().unwrap_or_else(|error| {
            tracing::warn!("no se pudieron leer las fuentes instaladas: {error}");
            Vec::new()
        })
    })
}

/// Posición de `font` en el selector «Fuente», que empieza con «Predeterminada». Una fuente que ya
/// no está instalada cae en esa.
fn font_index(font: Option<&str>, families: &[String]) -> i32 {
    font.and_then(|font| families.iter().position(|family| family == font))
        .and_then(|index| i32::try_from(index + 1).ok())
        .unwrap_or(0)
}

/// Fuente que corresponde a la posición del selector; `None` es la predeterminada. Sin lista de
/// fuentes no hubo nada que elegir y se conserva `current`.
fn font_at(index: i32, families: &[String], current: Option<String>) -> Option<String> {
    if families.is_empty() {
        return current;
    }
    usize::try_from(index)
        .ok()
        .and_then(|index| index.checked_sub(1))
        .and_then(|index| families.get(index))
        .cloned()
}

/// Los motores de OCR, en el orden del selector de `settings-window.slint`.
const OCR_ENGINES: [OcrEngine; 2] = [OcrEngine::Windows, OcrEngine::Paddle];

/// Posición de `engine` en el selector «Motor de OCR».
fn ocr_engine_index(engine: OcrEngine) -> i32 {
    OCR_ENGINES
        .iter()
        .position(|candidate| *candidate == engine)
        .and_then(|index| i32::try_from(index).ok())
        .unwrap_or(0)
}

/// Motor que corresponde a la posición del selector; una posición inválida da el de por defecto.
fn ocr_engine_at(index: i32) -> OcrEngine {
    usize::try_from(index)
        .ok()
        .and_then(|index| OCR_ENGINES.get(index))
        .copied()
        .unwrap_or_default()
}

/// Aviso bajo el selector cuando PaddleOCR no puede funcionar; vacío si puede.
fn ocr_engine_note(reason: Option<Unavailable>) -> String {
    match reason {
        None => String::new(),
        Some(Unavailable::NoAvx2) => tr(
            "PaddleOCR no está disponible: el procesador no admite AVX2. Se usa el OCR de Windows.",
        ),
        Some(Unavailable::DirectMlMissing) => tr(
            "PaddleOCR no está disponible: falta DirectML.dll en Windows (viene con Windows 10 1903 o posterior). Se usa el OCR de Windows.",
        ),
        Some(Unavailable::EngineMissing | Unavailable::ModelsMissing) => tr(
            "PaddleOCR no está disponible: faltan nawisimi-ocr.exe o su carpeta models junto a nawisimi.exe. Se usa el OCR de Windows.",
        ),
    }
}

/// Cuántos atajos hay, en el orden de [`shortcut_labels`].
const SHORTCUT_COUNT: usize = 3;

fn shortcut_labels() -> [String; SHORTCUT_COUNT] {
    [
        tr("Abrir la ventana para escribir"),
        tr("Traducir el texto seleccionado"),
        tr("Reconocer y traducir el texto de una región de la pantalla (OCR)"),
    ]
}

thread_local! {
    // Una sola ventana de configuración: abrirla de nuevo la trae al frente.
    static VIEW: RefCell<Option<Rc<SettingsView>>> = const { RefCell::new(None) };
}

/// Abre la ventana de configuración (o la trae al frente si ya está abierta).
pub fn open() {
    present(None);
}

/// Abre la configuración en la sección de un servicio (menú ⋯ de su tarjeta y tarjetas de
/// servicios con error).
pub fn open_at_provider(provider_id: &str) {
    present(Some(provider_id));
}

/// Abre la configuración en el primer servicio disponible, para quien no tiene ninguno activo.
pub fn open_at_first_provider() {
    let first = registry::translate_descriptors()
        .first()
        .map(|descriptor| descriptor.id);
    present(first);
}

/// Actualiza el tema de la ventana si está abierta (lo llama la propia ventana al guardar).
pub(super) fn refresh_theme() {
    let view = VIEW.with(|cell| cell.borrow().clone());
    if let Some(view) = view {
        super::refresh_secondary_theme(&view.ui);
    }
}

/// La ventana principal cambió la cuenta en uso: si esta está abierta, mueve la marca «En uso» sin
/// tocar lo que se esté editando.
pub(super) fn accounts_changed() {
    let view = VIEW.with(|cell| cell.borrow().clone());
    if let Some(view) = view {
        view.show_accounts();
        view.refresh_services();
    }
}

/// Etiqueta de un campo del esquema para mostrar. Los proveedores las declaran en inglés: con la
/// interfaz en inglés se muestran tal cual y en español se traducen con la tabla de aquí (si una
/// no está, se muestra en inglés; hay una prueba que avisa cuando falta alguna).
fn field_label(label: &str) -> String {
    if i18n::current() == UiLang::English {
        return label.to_owned();
    }
    let translated = match label {
        "API key" => "Clave de API",
        "English variant" => "Variante de inglés",
        "Portuguese variant" => "Variante de portugués",
        "Custom server URL (optional)" => "URL de un servidor propio (opcional)",
        "Base URL" => "URL base",
        "Base URL (for testing)" => "URL base (para pruebas)",
        "Model" => "Modelo",
        "Temperature (0 to 2, empty = server default)" => {
            "Temperatura (0 a 2; vacío = la del servidor)"
        }
        "System prompt (role and rules; {source} and {target} are replaced)" => {
            "Instrucción del sistema (rol y reglas; {source} y {target} se reemplazan)"
        }
        "Message template ({source}, {target} and {text} are replaced)" => {
            "Plantilla del mensaje ({source}, {target} y {text} se reemplazan)"
        }
        "Extra parameters (JSON added to the request; model, messages, stream, n and tools are ignored)" => {
            "Parámetros adicionales (JSON que se agrega a la petición; se ignoran model, messages, stream, n y tools)"
        }
        "Voice (for example es-MX-JorgeNeural)" => "Voz (por ejemplo es-MX-JorgeNeural)",
        other => other,
    };
    translated.to_owned()
}

// ---------------------------------------------------------------------------------------------
// Validaciones (lógica pura)
// ---------------------------------------------------------------------------------------------

/// Comprueba que `text` sea una dirección `esquema://servidor[:puerto][/ruta]` sin usuario ni
/// clave: el `config.toml` no es un lugar seguro para ellos. Los mensajes nunca repiten el texto:
/// podría llevar una clave.
fn validate_url(text: &str, schemes: &[&str]) -> Result<(), String> {
    let text = text.trim();
    let accepted = schemes
        .iter()
        .map(|scheme| format!("{scheme}://"))
        .collect::<Vec<_>>()
        .join(", ");
    if text.chars().any(char::is_whitespace) {
        return Err(tr("La dirección no puede tener espacios."));
    }
    let Some((scheme, rest)) = text.split_once("://") else {
        return Err(tr_args(
            "Escribe la dirección completa, que empiece con {}",
            &[&accepted],
        ));
    };
    if !schemes
        .iter()
        .any(|candidate| candidate.eq_ignore_ascii_case(scheme))
    {
        return Err(tr_args("La dirección debe empezar con {}", &[&accepted]));
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let (has_userinfo, host_port) = match authority.rsplit_once('@') {
        Some((_, host_port)) => (true, host_port),
        None => (false, authority),
    };
    if has_userinfo {
        return Err(tr(
            "Quita el usuario y la clave de la dirección: aquí no se guardan.",
        ));
    }
    let (host, port) = split_host_port(host_port)?;
    if host.is_empty() {
        return Err(tr("Falta el nombre del servidor."));
    }
    if let Some(port) = port
        && !matches!(port.parse::<u16>(), Ok(1..))
    {
        return Err(tr("El puerto debe ser un número entre 1 y 65535."));
    }
    Ok(())
}

/// Separa `servidor:puerto`, con IPv6 entre corchetes (`[::1]:8080`).
fn split_host_port(text: &str) -> Result<(&str, Option<&str>), String> {
    if let Some(rest) = text.strip_prefix('[') {
        let (host, after) = rest
            .split_once(']')
            .ok_or_else(|| tr("Falta cerrar el corchete de la dirección IPv6."))?;
        return match after {
            "" => Ok((host, None)),
            _ => after
                .strip_prefix(':')
                .map(|port| (host, Some(port)))
                .ok_or_else(|| tr("Después de ] solo puede ir el puerto.")),
        };
    }
    match text.rsplit_once(':') {
        Some((host, _)) if host.contains(':') => Err(tr(
            "Una dirección IPv6 va entre corchetes, por ejemplo [::1].",
        )),
        Some((host, port)) => Ok((host, Some(port))),
        None => Ok((text, None)),
    }
}

/// Valida el proxy: vacío es «sin proxy» (`None`); si no, una URL http, https o socks5 sin
/// usuario ni clave (el `config.toml` no es un lugar seguro para ellos).
fn validate_proxy(text: &str) -> Result<Option<String>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    validate_url(text, &["http", "https", "socks5"])?;
    Ok(Some(text.to_owned()))
}

/// Resultado de revisar los atajos.
#[derive(Debug, PartialEq, Eq)]
struct ShortcutCheck {
    /// Texto normalizado de cada atajo (`alt+shift+t` → `Alt+Shift+T`); vacío si no hay atajo.
    canonical: Vec<String>,
    /// Un mensaje por atajo; vacío si está bien.
    errors: Vec<String>,
}

impl ShortcutCheck {
    fn is_ok(&self) -> bool {
        self.errors.iter().all(String::is_empty)
    }
}

/// Valida los atajos con el mismo lector que usa el registro de teclas y busca repetidos. Un
/// texto vacío es «sin atajo» y puede repetirse.
fn validate_shortcuts(labels: &[impl AsRef<str>], texts: &[String]) -> ShortcutCheck {
    let mut canonical = Vec::new();
    let mut errors = Vec::new();
    let mut parsed: Vec<Option<Hotkey>> = Vec::new();
    for text in texts {
        let text = text.trim();
        if text.is_empty() {
            canonical.push(String::new());
            parsed.push(None);
            errors.push(String::new());
            continue;
        }
        match Hotkey::parse(text) {
            Ok(hotkey) => {
                let duplicate = parsed
                    .iter()
                    .position(|other| *other == Some(hotkey))
                    .and_then(|other| labels.get(other));
                errors.push(duplicate.map_or_else(String::new, |label| {
                    tr_args(
                        "Ya se usa en «{}». Elige otra combinación.",
                        &[&label.as_ref()],
                    )
                }));
                canonical.push(canonical_shortcut(text));
                parsed.push(Some(hotkey));
            }
            Err(_) => {
                errors.push(tr(
                    "Combinación no válida. Usa uno o más modificadores (Ctrl, Alt, Shift, Win) \
                     y una tecla (A–Z, 0–9, F1–F24 o Space), por ejemplo Alt+Shift+T.",
                ));
                canonical.push(text.to_owned());
                parsed.push(None);
            }
        }
    }
    ShortcutCheck { canonical, errors }
}

/// Mensaje tras guardar los atajos: «Guardado.» solo si todos quedaron registrados.
fn saved_shortcuts_message(unregistered: &crate::hotkeys::Unregistered) -> String {
    if unregistered.listener_failed {
        return tr("Guardado, pero no se pudo iniciar la escucha de atajos. Reinicia nawisimi.");
    }
    match unregistered.shortcuts.as_slice() {
        [] => tr("Guardado."),
        [one] => tr_args("Guardado, pero este atajo ya lo usa otra app: {}", &[one]),
        many => tr_args(
            "Guardado, pero estos atajos ya los usa otra app: {}",
            &[&many.join(", ")],
        ),
    }
}

/// Escribe un atajo ya válido con mayúsculas y orden fijos: `Ctrl+Alt+Shift+Win+Tecla`.
fn canonical_shortcut(text: &str) -> String {
    let (mut ctrl, mut alt, mut shift, mut win) = (false, false, false, false);
    let mut key = String::new();
    for part in text.split('+').map(str::trim) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => ctrl = true,
            "alt" => alt = true,
            "shift" => shift = true,
            "win" => win = true,
            "space" => key = "Space".to_owned(),
            other => key = other.to_ascii_uppercase(),
        }
    }
    let mut parts = Vec::new();
    for (on, name) in [(ctrl, "Ctrl"), (alt, "Alt"), (shift, "Shift"), (win, "Win")] {
        if on {
            parts.push(name.to_owned());
        }
    }
    parts.push(key);
    parts.join("+")
}

// ---------------------------------------------------------------------------------------------
// Lista de servicios (lógica pura)
// ---------------------------------------------------------------------------------------------

/// Un servicio en la lista, en el orden en que se muestra.
#[derive(Debug, PartialEq, Eq)]
struct ServiceEntry {
    id: String,
    enabled: bool,
}

/// Los servicios que este binario conoce (`all`), en el orden guardado. Los que no están en él van
/// después: primero los activos y luego los demás, en el orden del registro.
///
/// La ventana principal usa el orden de `enabled_providers`. Si no coincide con el guardado (un
/// archivo editado a mano), manda ese: los activos se reparten los lugares que ya ocupan.
fn ordered_services(config: &AppConfig, all: &[&str]) -> Vec<ServiceEntry> {
    let enabled = &config.enabled_providers;
    let mut list: Vec<ServiceEntry> = Vec::new();
    let candidates = config.provider_order.iter().chain(enabled);
    for id in candidates.map(String::as_str).chain(all.iter().copied()) {
        if all.contains(&id) && !list.iter().any(|entry| entry.id == id) {
            list.push(ServiceEntry {
                id: id.to_owned(),
                enabled: enabled.iter().any(|candidate| candidate == id),
            });
        }
    }
    let mut active: Vec<&String> = Vec::new();
    for id in enabled {
        if all.contains(&id.as_str()) && !active.contains(&id) {
            active.push(id);
        }
    }
    for (entry, id) in list.iter_mut().filter(|entry| entry.enabled).zip(active) {
        entry.id.clone_from(id);
    }
    list
}

/// Guarda la lista en la configuración. Los ids activos que este binario no conoce se conservan,
/// al final: son del usuario aunque esta edición no los incluya.
fn store_services(config: &mut AppConfig, list: Vec<ServiceEntry>, all: &[&str]) {
    let unknown: Vec<String> = config
        .enabled_providers
        .iter()
        .filter(|id| !all.contains(&id.as_str()))
        .cloned()
        .collect();
    config.enabled_providers = list
        .iter()
        .filter(|entry| entry.enabled)
        .map(|entry| entry.id.clone())
        .chain(unknown)
        .collect();
    config.provider_order = list.into_iter().map(|entry| entry.id).collect();
}

/// Activa o desactiva un servicio sin cambiarlo de lugar.
fn set_enabled(config: &mut AppConfig, id: &str, on: bool, all: &[&str]) {
    let mut list = ordered_services(config, all);
    if let Some(entry) = list.iter_mut().find(|entry| entry.id == id) {
        entry.enabled = on;
        store_services(config, list, all);
    }
}

/// Sube (`delta` negativo) o baja un lugar un servicio, activo o no. Devuelve `false` si ya está
/// en el borde.
fn move_service(config: &mut AppConfig, id: &str, delta: i32, all: &[&str]) -> bool {
    let mut list = ordered_services(config, all);
    let Some(current) = list.iter().position(|entry| entry.id == id) else {
        return false;
    };
    let target = if delta < 0 {
        current.checked_sub(1)
    } else {
        Some(current + 1).filter(|&next| next < list.len())
    };
    let Some(target) = target else {
        return false;
    };
    list.swap(current, target);
    store_services(config, list, all);
    true
}
// ---------------------------------------------------------------------------------------------
// Formulario de un servicio (lógica pura)
// ---------------------------------------------------------------------------------------------

/// Lo que el usuario tiene escrito en un campo.
#[derive(Debug, Clone, PartialEq)]
enum Input {
    /// Texto, URL, número y secreto: se interpretan al guardar.
    Text(String),
    Select(usize),
    Toggle(bool),
}

struct FieldState {
    key: &'static str,
    label: String,
    kind: FieldKind,
    required: bool,
    input: Input,
    /// Lo que había al cargar o al guardar por última vez.
    saved: Input,
    /// Para un secreto: ya hay uno guardado. El campo nunca lo muestra.
    has_secret: bool,
    error: String,
}

struct FormState {
    provider_id: String,
    note: String,
    schema: SettingsSchema,
    fields: Vec<FieldState>,
}

impl FormState {
    /// `values` trae los valores guardados con los defectos del esquema aplicados.
    fn new(
        provider_id: &str,
        note: String,
        schema: SettingsSchema,
        values: &SettingsValues,
    ) -> Self {
        let fields = schema
            .fields
            .iter()
            .map(|field| {
                let input = match &field.kind {
                    FieldKind::Text { .. }
                    | FieldKind::Url { .. }
                    | FieldKind::Template { .. }
                    | FieldKind::Json { .. } => {
                        Input::Text(values.text(field.key).unwrap_or_default().to_owned())
                    }
                    // Nunca se vuelca un secreto guardado en el formulario.
                    FieldKind::Secret => Input::Text(String::new()),
                    FieldKind::Number { .. } => Input::Text(
                        values
                            .number(field.key)
                            .map(format_number)
                            .unwrap_or_default(),
                    ),
                    FieldKind::Select { options, default } => Input::Select(
                        options
                            .iter()
                            .position(|option| Some(option.as_str()) == values.text(field.key))
                            .unwrap_or(*default),
                    ),
                    FieldKind::Toggle { default } => {
                        Input::Toggle(values.toggle(field.key).unwrap_or(*default))
                    }
                };
                FieldState {
                    key: field.key,
                    label: field_label(field.label),
                    kind: field.kind.clone(),
                    required: field.required,
                    saved: input.clone(),
                    input,
                    has_secret: field.kind == FieldKind::Secret && values.text(field.key).is_some(),
                    error: String::new(),
                }
            })
            .collect();
        Self {
            provider_id: provider_id.to_owned(),
            note,
            schema,
            fields,
        }
    }

    /// Interpreta lo escrito. Devuelve `None` si algún valor no es válido (con el error en su
    /// campo). Si todo es válido devuelve los valores y las etiquetas de los campos obligatorios
    /// que siguen vacíos; esos no impiden guardar, pero se marcan.
    fn collect(&mut self) -> Option<(SettingsValues, Vec<String>)> {
        let mut entries: Vec<(String, SettingValue)> = Vec::new();
        let mut valid = true;
        for field in &mut self.fields {
            field.error.clear();
            match (&field.kind, &field.input) {
                // Una plantilla igual a la de por defecto tampoco se guarda (lo filtra el
                // almacén), así que no hace falta tratarla aparte.
                (
                    FieldKind::Text { .. } | FieldKind::Secret | FieldKind::Template { .. },
                    Input::Text(text),
                ) => {
                    let text = text.trim();
                    if !text.is_empty() {
                        entries.push((field.key.to_owned(), SettingValue::Text(text.to_owned())));
                    }
                }
                (FieldKind::Json { .. }, Input::Text(text)) => {
                    let text = text.trim();
                    if text.is_empty() {
                        continue;
                    }
                    if is_json_object(text) {
                        entries.push((field.key.to_owned(), SettingValue::Text(text.to_owned())));
                    } else {
                        field.error = tr("Escribe un objeto JSON, entre llaves: \
                             {\"thinking\": {\"type\": \"disabled\"}}.");
                        valid = false;
                    }
                }
                (FieldKind::Url { .. }, Input::Text(text)) => {
                    let text = text.trim();
                    if text.is_empty() {
                        continue;
                    }
                    match validate_url(text, &["http", "https"]) {
                        Ok(()) => entries
                            .push((field.key.to_owned(), SettingValue::Text(text.to_owned()))),
                        Err(message) => {
                            field.error = message;
                            valid = false;
                        }
                    }
                }
                (FieldKind::Number { min, max, .. }, Input::Text(text)) => {
                    let text = text.trim();
                    if text.is_empty() {
                        continue;
                    }
                    match parse_number(text, *min, *max) {
                        Some(number) => {
                            entries.push((field.key.to_owned(), SettingValue::Number(number)));
                        }
                        None => {
                            field.error = tr_args(
                                "Escribe un número entre {} y {}.",
                                &[&format_number(*min), &format_number(*max)],
                            );
                            valid = false;
                        }
                    }
                }
                (FieldKind::Select { options, .. }, Input::Select(index)) => {
                    if let Some(option) = options.get(*index) {
                        entries.push((field.key.to_owned(), SettingValue::Text(option.clone())));
                    }
                }
                (FieldKind::Toggle { .. }, Input::Toggle(on)) => {
                    entries.push((field.key.to_owned(), SettingValue::Toggle(*on)));
                }
                _ => {}
            }
        }
        if !valid {
            return None;
        }
        let values = SettingsValues::with_defaults(&self.schema, entries);
        let missing: Vec<&str> = values.missing(&self.schema);
        let mut missing_labels = Vec::new();
        for field in &mut self.fields {
            // Un secreto vacío con otro ya guardado conserva el guardado: no falta nada.
            let covered = field.has_secret && field.kind == FieldKind::Secret;
            if missing.contains(&field.key) && !covered {
                field.error = tr("Falta completar este campo.");
                missing_labels.push(field.label.clone());
            }
        }
        Some((values, missing_labels))
    }

    fn rows(&self) -> Vec<FormFieldRow> {
        self.fields
            .iter()
            .map(|field| {
                let default_text = match &field.kind {
                    FieldKind::Template { default } => default.as_str(),
                    _ => "",
                };
                let (kind, text, placeholder, options, selected, toggle) =
                    match (&field.kind, &field.input) {
                        (FieldKind::Template { .. }, Input::Text(text)) => (
                            FormFieldKind::Multiline,
                            text.clone(),
                            String::new(),
                            Vec::new(),
                            0,
                            false,
                        ),
                        (FieldKind::Json { placeholder }, Input::Text(text)) => (
                            FormFieldKind::Multiline,
                            text.clone(),
                            placeholder.clone(),
                            Vec::new(),
                            0,
                            false,
                        ),
                        (FieldKind::Secret, Input::Text(text)) => (
                            FormFieldKind::Secret,
                            text.clone(),
                            if field.has_secret {
                                tr("Vacío = conservar la guardada")
                            } else {
                                tr("Pega aquí la clave")
                            },
                            Vec::new(),
                            0,
                            false,
                        ),
                        (FieldKind::Select { options, .. }, Input::Select(index)) => (
                            FormFieldKind::Select,
                            String::new(),
                            String::new(),
                            options.clone(),
                            i32::try_from(*index).unwrap_or(0),
                            false,
                        ),
                        (FieldKind::Toggle { .. }, Input::Toggle(on)) => (
                            FormFieldKind::Toggle,
                            String::new(),
                            String::new(),
                            Vec::new(),
                            0,
                            *on,
                        ),
                        (FieldKind::Number { .. }, Input::Text(text)) => (
                            FormFieldKind::Number,
                            text.clone(),
                            String::new(),
                            Vec::new(),
                            0,
                            false,
                        ),
                        (kind, Input::Text(text)) => (
                            FormFieldKind::Text,
                            text.clone(),
                            text_placeholder(kind),
                            Vec::new(),
                            0,
                            false,
                        ),
                        _ => (
                            FormFieldKind::Text,
                            String::new(),
                            String::new(),
                            Vec::new(),
                            0,
                            false,
                        ),
                    };
                FormFieldRow {
                    key: field.key.into(),
                    kind,
                    label: field.label.as_str().into(),
                    required: field.required,
                    text: text.as_str().into(),
                    placeholder: placeholder.as_str().into(),
                    options: ModelRc::new(VecModel::from(
                        options
                            .iter()
                            .map(|option| SharedString::from(option.as_str()))
                            .collect::<Vec<_>>(),
                    )),
                    selected,
                    toggle,
                    has_secret: field.has_secret,
                    default_text: default_text.into(),
                    error: field.error.as_str().into(),
                }
            })
            .collect()
    }
}

/// Sugerencia gris de un campo de texto vacío.
fn text_placeholder(kind: &FieldKind) -> String {
    match kind {
        FieldKind::Url { .. } => "https://…".to_owned(),
        _ => String::new(),
    }
}

/// `true` si `text` es un objeto JSON (`{…}`): un número o una lista no sirven como parámetros.
fn is_json_object(text: &str) -> bool {
    matches!(
        serde_json::from_str::<serde_json::Value>(text),
        Ok(serde_json::Value::Object(_))
    )
}

/// Lee un número con punto o coma decimal; `None` si no es un número o sale del rango.
fn parse_number(text: &str, min: f64, max: f64) -> Option<f64> {
    let number: f64 = text.trim().replace(',', ".").parse().ok()?;
    (number.is_finite() && (min..=max).contains(&number)).then_some(number)
}

/// `2` en vez de `2.0`.
fn format_number(value: f64) -> String {
    format!("{value}")
}

// ---------------------------------------------------------------------------------------------
// Ventana
// ---------------------------------------------------------------------------------------------

struct State {
    translators: Vec<ProviderDescriptor<dyn TranslateProvider>>,
    selected: Option<String>,
    form: Option<FormState>,
    form_message: Option<(String, bool)>,
    shortcut_texts: Vec<String>,
    shortcut_errors: Vec<String>,
    /// Atajo que se está grabando.
    recording: Option<usize>,
    /// Los atajos globales están sueltos: desde que empieza la grabación hasta que se cancela o se
    /// sueltan las teclas.
    hotkeys_suspended: bool,
    accounts: accounts::AccountsPage,
}

struct SettingsView {
    ui: SettingsWindow,
    services: Rc<VecModel<ServiceRow>>,
    shortcuts: Rc<VecModel<ShortcutRow>>,
    /// Cuentas del servicio compatible con OpenAI.
    accounts: Rc<VecModel<AccountRow>>,
    /// Modelos que se muestran en «Buscar modelos».
    models: Rc<VecModel<SharedString>>,
    state: RefCell<State>,
}

fn present(provider_id: Option<&str>) {
    let view = VIEW.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            match SettingsView::new() {
                Ok(view) => *slot = Some(view),
                Err(error) => {
                    tracing::error!("no se pudo crear la ventana de configuración: {error}")
                }
            }
        }
        slot.clone()
    });
    if let Some(view) = view {
        view.present(provider_id);
    }
}

fn with_view(weak: &Weak<SettingsView>, action: impl FnOnce(&SettingsView)) {
    if let Some(view) = weak.upgrade() {
        action(&view);
    }
}

fn strings(items: impl IntoIterator<Item = impl AsRef<str>>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(
        items
            .into_iter()
            .map(|item| SharedString::from(item.as_ref()))
            .collect::<Vec<_>>(),
    ))
}

impl SettingsView {
    fn new() -> Result<Rc<Self>, slint::PlatformError> {
        let ui = SettingsWindow::new()?;
        super::setup_secondary_window(&ui);
        ui.set_packaged(is_packaged());
        let services = Rc::new(VecModel::default());
        ui.set_services(services.clone().into());
        let shortcuts = Rc::new(VecModel::default());
        ui.set_shortcuts(shortcuts.clone().into());
        let view = Rc::new(Self {
            ui,
            services,
            shortcuts,
            accounts: Rc::default(),
            models: Rc::default(),
            state: RefCell::new(State {
                translators: registry::translate_descriptors(),
                selected: None,
                form: None,
                form_message: None,
                shortcut_texts: Vec::new(),
                shortcut_errors: Vec::new(),
                recording: None,
                hotkeys_suspended: false,
                accounts: accounts::AccountsPage::default(),
            }),
        });
        view.connect();
        view.connect_accounts();
        Ok(view)
    }

    fn connect(self: &Rc<Self>) {
        let ui = &self.ui;
        let weak = Rc::downgrade(self);
        ui.on_save_general({
            let weak = weak.clone();
            move || with_view(&weak, SettingsView::save_general)
        });
        ui.on_select_service({
            let weak = weak.clone();
            move |index| with_view(&weak, |view| view.select_row(index))
        });
        ui.on_toggle_service({
            let weak = weak.clone();
            move |on| with_view(&weak, |view| view.toggle_service(on))
        });
        ui.on_move_service({
            let weak = weak.clone();
            move |delta| with_view(&weak, |view| view.move_service(delta))
        });
        ui.on_field_edited({
            let weak = weak.clone();
            move |index, text| {
                with_view(&weak, |view| {
                    view.set_input(index, |_| Input::Text(text.to_string()));
                });
            }
        });
        ui.on_field_selected({
            let weak = weak.clone();
            move |index, selected| {
                with_view(&weak, |view| {
                    view.set_input(index, |_| {
                        Input::Select(usize::try_from(selected).unwrap_or(0))
                    });
                });
            }
        });
        ui.on_field_toggled({
            let weak = weak.clone();
            move |index, on| {
                with_view(&weak, |view| view.set_input(index, |_| Input::Toggle(on)));
            }
        });
        ui.on_clear_secret({
            let weak = weak.clone();
            move |index| with_view(&weak, |view| view.clear_secret(index))
        });
        ui.on_restore_field({
            let weak = weak.clone();
            move |index| with_view(&weak, |view| view.restore_field(index))
        });
        ui.on_save_service({
            let weak = weak.clone();
            move || with_view(&weak, SettingsView::save_service)
        });
        ui.on_shortcut_edited({
            let weak = weak.clone();
            move |index, text| {
                with_view(&weak, |view| view.edit_shortcut(index, text.as_str()));
            }
        });
        ui.on_record_shortcut({
            let weak = weak.clone();
            move |index| with_view(&weak, |view| view.record_shortcut(index))
        });
        ui.on_shortcut_key_changed({
            let weak = weak.clone();
            move |pressed| with_view(&weak, |view| view.shortcut_key_changed(pressed))
        });
        ui.on_stop_recording({
            let weak = weak.clone();
            move || with_view(&weak, SettingsView::stop_recording)
        });
        ui.window().on_close_requested({
            let weak = weak.clone();
            move || {
                with_view(&weak, SettingsView::stop_recording);
                slint::CloseRequestResponse::HideWindow
            }
        });
        ui.on_save_shortcuts({
            let weak = weak.clone();
            move || with_view(&weak, SettingsView::save_shortcuts)
        });
        ui.on_reset_shortcuts(move || with_view(&weak, SettingsView::reset_shortcuts));
    }

    /// Muestra la ventana con los valores guardados, o la trae al frente si ya está abierta (sin
    /// tocar lo que el usuario esté editando).
    fn present(&self, provider_id: Option<&str>) {
        let visible = self.ui.window().is_visible();
        if !visible {
            self.ui.set_section(0);
            self.ui.set_services_expanded(false);
            self.state.borrow_mut().selected = None;
            self.refresh_all();
        } else {
            // La cuenta en uso pudo cambiar desde la ventana principal.
            self.show_accounts();
        }
        if let Some(provider_id) = provider_id {
            self.ui.set_services_expanded(true);
            // Sin un servicio elegido no hay página que mostrar.
            if self.select_provider(provider_id) {
                self.ui.set_section(1);
            }
        }
        if let Err(error) = super::show_and_focus(&self.ui) {
            tracing::error!("no se pudo mostrar la configuración: {error}");
        }
    }

    fn refresh_all(&self) {
        self.refresh_general();
        self.refresh_services();
        self.reload_form();
        self.refresh_shortcuts_from_config();
    }

    // --- General --------------------------------------------------------------------------

    fn refresh_general(&self) {
        let config = app::core().config();
        let voices = registry::tts_descriptors();
        self.ui.set_language_names(strings(
            langs_in_order().iter().map(|lang| lang_name(*lang)),
        ));
        self.ui.set_theme_names(strings(theme_names()));
        self.ui
            .set_voice_names(strings(voices.iter().map(|voice| voice.display_name)));
        self.ui.set_target_index(lang_index(config.target_lang));
        self.ui
            .set_alternate_index(lang_index(config.alternate_lang));
        self.ui.set_ui_language_index(
            UI_LANGUAGES
                .iter()
                .position(|candidate| *candidate == config.ui_lang)
                .and_then(|index| i32::try_from(index).ok())
                .unwrap_or(0),
        );
        self.ui.set_theme_index(
            THEMES
                .iter()
                .position(|mode| *mode == config.theme)
                .and_then(|index| i32::try_from(index).ok())
                .unwrap_or(0),
        );
        self.ui.set_ui_scale_index(ui_scale_index(config.ui_scale));
        let families = font_families();
        self.ui.set_font_names(strings(
            std::iter::once(tr("Predeterminada")).chain(families.iter().cloned()),
        ));
        self.ui
            .set_font_index(font_index(config.font_family.as_deref(), families));
        self.ui
            .set_text_size_names(strings(TEXT_SIZES.iter().map(|size| format!("{size} px"))));
        self.ui
            .set_text_size_index(text_size_index(config.text_size));
        // Una voz desconocida cae en la de Windows, igual que `app::build_tts`.
        let voice = voices
            .iter()
            .position(|voice| voice.id == config.tts_provider)
            .or_else(|| {
                voices
                    .iter()
                    .position(|voice| voice.id == registry::WINDOWS_SPEECH.id)
            })
            .and_then(|index| i32::try_from(index).ok())
            .unwrap_or(0);
        self.ui.set_voice_index(voice);
        self.ui
            .set_ocr_engine_index(ocr_engine_index(config.ocr_engine));
        self.ui
            .set_ocr_engine_note(ocr_engine_note(app::core().paddle_unavailable()).into());
        self.ui
            .set_proxy_text(config.proxy.as_deref().unwrap_or_default().into());
        self.ui.set_check_updates(config.check_updates);
        self.ui.set_start_with_windows(autostart::is_enabled());
        self.ui.set_general_message("".into());
    }

    fn save_general(&self) {
        let target = lang_at(self.ui.get_target_index());
        let alternate = lang_at(self.ui.get_alternate_index());
        let proxy = match validate_proxy(self.ui.get_proxy_text().as_str()) {
            Ok(proxy) => proxy,
            Err(message) => {
                self.set_general_message(&tr_args("Proxy no válido. {}", &[&message]), true);
                return;
            }
        };
        let theme = usize::try_from(self.ui.get_theme_index())
            .ok()
            .and_then(|index| THEMES.get(index))
            .copied()
            .unwrap_or(ThemeMode::System);
        let ui_lang = usize::try_from(self.ui.get_ui_language_index())
            .ok()
            .and_then(|index| UI_LANGUAGES.get(index))
            .copied()
            .unwrap_or(UiLanguage::System);
        let ui_scale = ui_scale_at(self.ui.get_ui_scale_index());
        let font_choice = self.ui.get_font_index();
        let text_size = text_size_at(self.ui.get_text_size_index());
        let check_updates = self.ui.get_check_updates();
        let ocr_engine = ocr_engine_at(self.ui.get_ocr_engine_index());
        let voices = registry::tts_descriptors();
        let voice = usize::try_from(self.ui.get_voice_index())
            .ok()
            .and_then(|index| voices.get(index))
            .map_or(registry::WINDOWS_SPEECH.id, |voice| voice.id);

        // Vive en el registro y no en la configuración. Se escribe solo si cambió.
        let start_with_windows = self.ui.get_start_with_windows();
        if start_with_windows != autostart::is_enabled()
            && let Err(error) = autostart::set_enabled(start_with_windows)
        {
            tracing::warn!("no se pudo cambiar el arranque con Windows: {error}");
            self.ui.set_start_with_windows(autostart::is_enabled());
            let message = if error.kind() == std::io::ErrorKind::PermissionDenied {
                tr(
                    "Windows tiene bloqueado el inicio de nawisimi. Habilítalo en el Administrador de tareas > Aplicaciones de arranque.",
                )
            } else {
                save_failed(&error.into())
            };
            self.set_general_message(&message, true);
            return;
        }

        let result = app::core().update_config(|config| {
            config.target_lang = target;
            config.alternate_lang = alternate;
            config.theme = theme;
            config.ui_lang = ui_lang;
            config.tts_provider = voice.to_owned();
            config.proxy = proxy;
            config.check_updates = check_updates;
            config.ui_scale = ui_scale;
            config.font_family = font_at(font_choice, font_families(), config.font_family.take());
            config.text_size = text_size;
            config.ocr_engine = ocr_engine;
        });
        match result {
            Ok(()) => {
                // Al volver al OCR de Windows, PaddleOCR devuelve su memoria sin esperar.
                app::core().ocr_engine_changed(ocr_engine);
                // El idioma se aplica antes de escribir el mensaje: «Guardado.» ya sale en el nuevo.
                i18n::apply(i18n::resolve(ui_lang));
                // El tamaño, antes de recolocar la ventana principal: ésta lo lee para su tamaño.
                super::scale::set_percent(ui_scale);
                super::scale_changed();
                self.refresh_language();
                self.set_general_message(&tr("Guardado."), false);
                super::main_window::config_changed();
                super::language_changed();
                refresh_all_themes();
            }
            Err(error) => self.set_general_message(&save_failed(&error), true),
        }
    }

    /// Vuelve a escribir los textos que arma Rust en esta ventana tras cambiar el idioma de la
    /// interfaz: los selectores (su orden depende del idioma), las etiquetas del formulario y los
    /// atajos. Conserva lo que el usuario tiene escrito sin guardar. Los errores y mensajes que
    /// ya estaban a la vista (campos marcados, atajos repetidos, «Guardado.») se borran: están
    /// escritos en el idioma anterior y reaparecen en el nuevo al volver a guardar.
    fn refresh_language(&self) {
        self.refresh_general();
        {
            let mut state = self.state.borrow_mut();
            state.form_message = None;
            state.shortcut_errors = vec![String::new(); SHORTCUT_COUNT];
            if let Some(form) = state.form.as_mut() {
                for (field, declared) in form.fields.iter_mut().zip(&form.schema.fields) {
                    field.label = field_label(declared.label);
                    field.error.clear();
                }
                form.note = service_note(&form.provider_id);
            }
        }
        self.ui.set_shortcuts_message("".into());
        self.ui.set_shortcuts_message_is_error(false);
        self.refresh_accounts_language();
        self.show_form();
        self.show_shortcuts();
    }

    fn set_general_message(&self, text: &str, is_error: bool) {
        self.ui.set_general_message(text.into());
        self.ui.set_general_message_is_error(is_error);
    }

    // --- Servicios ------------------------------------------------------------------------

    fn refresh_services(&self) {
        let config = app::core().config();
        let broken = app::core().broken_providers();
        let state = self.state.borrow();
        let all: Vec<&str> = state.translators.iter().map(|d| d.id).collect();
        let ordered = ordered_services(&config, &all);
        // El registro es fijo para la ventana. Actualizar el modelo conserva los controles
        // existentes y evita perder el foco al elegir otro formulario.
        for (position, entry) in ordered.iter().enumerate() {
            let name = state
                .translators
                .iter()
                .find(|d| d.id == entry.id)
                .map_or(entry.id.as_str(), |d| d.display_name);
            let row = ServiceRow {
                id: entry.id.as_str().into(),
                name: name.into(),
                enabled: entry.enabled,
                selected: state.selected.as_deref() == Some(entry.id.as_str()),
                needs_setup: entry.enabled && broken.iter().any(|b| b.id == entry.id),
                can_move_up: position > 0,
                can_move_down: position + 1 < ordered.len(),
            };
            if row.selected {
                self.ui.set_selected_service(row.clone());
            }
            match self.services.row_data(position) {
                Some(previous) if previous != row => self.services.set_row_data(position, row),
                None => self.services.push(row),
                _ => {}
            }
        }
    }

    fn row_id(&self, index: i32) -> Option<SharedString> {
        self.services
            .row_data(usize::try_from(index).ok()?)
            .map(|row| row.id)
    }

    fn selected_id(&self) -> Option<String> {
        self.state.borrow().selected.clone()
    }

    fn select_row(&self, index: i32) {
        let Some(id) = self.row_id(index) else { return };
        let already_selected = self.state.borrow().selected.as_deref() == Some(id.as_str());
        if !already_selected {
            self.select_provider(id.as_str());
        } else if self.ui.get_section() != 1 {
            // La página se vuelve a crear con las filas del modelo, que no llevan lo escrito desde
            // entonces: sin esto, «Guardar» escribiría valores que no se ven.
            self.show_form();
        }
    }

    /// Elige un servicio y arma su formulario. Un id que no es de traducción se ignora y devuelve
    /// `false`.
    fn select_provider(&self, provider_id: &str) -> bool {
        {
            let mut state = self.state.borrow_mut();
            if !state.translators.iter().any(|d| d.id == provider_id) {
                return false;
            }
            state.selected = Some(provider_id.to_owned());
            state.form_message = None;
        }
        self.reload_form();
        self.refresh_services();
        true
    }

    /// Vuelve a armar el formulario del servicio elegido con lo guardado.
    fn reload_form(&self) {
        // Cambiar de servicio descarta lo no guardado, también la cuenta en edición.
        self.state.borrow_mut().accounts.reset();
        let selected = self.state.borrow().selected.clone();
        if selected.as_deref() == Some(accounts::SERVICE) {
            self.open_accounts();
            return;
        }
        // Oculta lo de las cuentas.
        self.show_accounts();
        let descriptor = selected.as_deref().and_then(|id| {
            self.state
                .borrow()
                .translators
                .iter()
                .find(|d| d.id == id)
                .copied()
        });
        let Some(descriptor) = descriptor else {
            self.state.borrow_mut().form = None;
            self.show_form();
            return;
        };
        let schema = (descriptor.settings_schema)();
        let mut message = None;
        let values = match app::core().provider_values(&schema, descriptor.id) {
            Ok(values) => values,
            Err(error) => {
                message = Some((
                    tr_args("No se pudo leer lo guardado: {}", &[&format!("{error:#}")]),
                    true,
                ));
                SettingsValues::with_defaults(&schema, [])
            }
        };
        let form = FormState::new(descriptor.id, service_note(descriptor.id), schema, &values);
        let mut state = self.state.borrow_mut();
        state.form = Some(form);
        if message.is_some() {
            state.form_message = message;
        }
        drop(state);
        self.show_form();
    }

    /// Pasa el estado del formulario a la ventana.
    fn show_form(&self) {
        let state = self.state.borrow();
        // Mientras se elige una plantilla no se ve el formulario.
        let is_hidden = state.accounts.is_picking();
        let name_row = state
            .accounts
            .name_row()
            .filter(|_| state.form.is_some() && !is_hidden);
        self.ui
            .set_account_name_field(ModelRc::new(VecModel::from(Vec::from_iter(name_row))));
        match state.form.as_ref().filter(|_| !is_hidden) {
            Some(form) => {
                self.ui.set_service_note(form.note.as_str().into());
                self.ui
                    .set_fields(ModelRc::new(VecModel::from(form.rows())));
            }
            None => {
                self.ui.set_service_note("".into());
                self.ui
                    .set_fields(ModelRc::new(VecModel::from(Vec::<FormFieldRow>::new())));
            }
        }
        drop(state);
        self.show_message();
    }

    fn show_message(&self) {
        let (text, is_error) = self.state.borrow().form_message.clone().unwrap_or_default();
        self.ui.set_form_message(text.into());
        self.ui.set_form_message_is_error(is_error);
    }

    fn set_form_message(&self, text: &str, is_error: bool) {
        self.state.borrow_mut().form_message = Some((text.to_owned(), is_error));
    }

    /// Guarda lo escrito en un campo sin rearmar la lista: rearmarla le quitaría el foco.
    fn set_input(&self, index: i32, change: impl FnOnce(&Input) -> Input) {
        let Ok(index) = usize::try_from(index) else {
            return;
        };
        if let Some(form) = self.state.borrow_mut().form.as_mut()
            && let Some(field) = form.fields.get_mut(index)
        {
            field.input = change(&field.input);
        }
        self.field_changed(index);
    }

    /// Ids de todos los servicios de traducción de este binario.
    fn service_ids(&self) -> Vec<&'static str> {
        let state = self.state.borrow();
        state.translators.iter().map(|d| d.id).collect()
    }

    fn toggle_service(&self, on: bool) {
        let Some(id) = self.selected_id() else { return };
        let all = self.service_ids();
        let result = app::core().update_config(|config| {
            set_enabled(config, id.as_str(), on, &all);
        });
        match result {
            Ok(()) => super::main_window::config_changed(),
            Err(error) => {
                self.set_form_message(&save_failed(&error), true);
                self.show_form();
            }
        }
        self.refresh_services();
    }

    fn move_service(&self, delta: i32) {
        let Some(id) = self.selected_id() else { return };
        let all = self.service_ids();
        let mut moved = false;
        let result = app::core().update_config(|config| {
            moved = move_service(config, id.as_str(), delta, &all);
        });
        match result {
            Ok(()) => {
                if moved {
                    super::main_window::config_changed();
                }
            }
            Err(error) => {
                self.set_form_message(&save_failed(&error), true);
                self.show_form();
            }
        }
        self.refresh_services();
    }

    fn save_service(&self) {
        if self.selected_id().as_deref() == Some(accounts::SERVICE) {
            self.save_account();
            return;
        }
        let outcome = {
            let mut state = self.state.borrow_mut();
            let Some(form) = state.form.as_mut() else {
                return;
            };
            match form.collect() {
                None => Err(tr("Revisa los campos marcados.")),
                Some((values, missing)) => {
                    let saved =
                        app::core().save_provider_values(&form.schema, &form.provider_id, &values);
                    match saved {
                        Ok(()) => Ok(missing),
                        Err(error) => Err(save_failed(&error)),
                    }
                }
            }
        };
        match outcome {
            Ok(missing) => {
                self.finish_form_save();
                if missing.is_empty() {
                    self.set_form_message(&tr("Guardado."), false);
                } else {
                    self.set_form_message(
                        &tr_args("Guardado. Falta completar: {}.", &[&missing.join(", ")]),
                        true,
                    );
                }
                super::main_window::config_changed();
            }
            Err(message) => self.set_form_message(&message, true),
        }
        self.show_form();
        self.refresh_services();
    }

    /// Tras guardar: la clave escrita ya está en el almacén, así que el campo se vacía y pasa a
    /// mostrar «Guardada».
    fn finish_form_save(&self) {
        let mut state = self.state.borrow_mut();
        let Some(form) = state.form.as_mut() else {
            return;
        };
        let saved = app::core()
            .provider_values(&form.schema, &form.provider_id)
            .ok();
        for field in &mut form.fields {
            if field.kind == FieldKind::Secret {
                field.input = Input::Text(String::new());
                if let Some(saved) = &saved {
                    field.has_secret = saved.text(field.key).is_some();
                }
            }
            field.saved = field.input.clone();
        }
    }

    /// Vuelve a escribir la plantilla por defecto en el campo. Se guarda con «Guardar», como
    /// cualquier otro cambio.
    fn restore_field(&self, index: i32) {
        {
            let mut state = self.state.borrow_mut();
            let field = usize::try_from(index)
                .ok()
                .and_then(|index| state.form.as_mut()?.fields.get_mut(index));
            if let Some(field) = field
                && let FieldKind::Template { default } = &field.kind
            {
                field.input = Input::Text(default.clone());
            }
        }
        self.show_form();
    }

    fn clear_secret(&self, index: i32) {
        // Un borrador todavía no tiene ninguna clave guardada.
        if self.state.borrow().accounts.is_draft() {
            return;
        }
        let target = {
            let state = self.state.borrow();
            let field = usize::try_from(index)
                .ok()
                .and_then(|index| state.form.as_ref()?.fields.get(index));
            state
                .form
                .as_ref()
                .zip(field)
                .map(|(form, field)| (form.provider_id.clone(), field.key))
        };
        let Some((provider_id, key)) = target else {
            return;
        };
        match app::core().clear_secret(&provider_id, key) {
            Ok(()) => {
                let mut state = self.state.borrow_mut();
                let field = usize::try_from(index)
                    .ok()
                    .and_then(|index| state.form.as_mut()?.fields.get_mut(index));
                if let Some(field) = field {
                    field.has_secret = false;
                }
                drop(state);
                self.set_form_message(&tr("Clave borrada."), false);
                super::main_window::config_changed();
            }
            Err(error) => self.set_form_message(
                &tr_args("No se pudo borrar: {}", &[&format!("{error:#}")]),
                true,
            ),
        }
        self.show_form();
        self.refresh_services();
    }

    // --- Atajos ---------------------------------------------------------------------------

    fn refresh_shortcuts_from_config(&self) {
        let shortcuts = app::core().config().shortcuts;
        let mut state = self.state.borrow_mut();
        state.shortcut_texts = shortcut_list(&shortcuts);
        state.shortcut_errors = vec![String::new(); SHORTCUT_COUNT];
        drop(state);
        self.ui.set_shortcuts_message("".into());
        self.show_shortcuts();
    }

    fn show_shortcuts(&self) {
        let state = self.state.borrow();
        let rows: Vec<ShortcutRow> = shortcut_labels()
            .iter()
            .enumerate()
            .map(|(index, label)| ShortcutRow {
                label: label.as_str().into(),
                text: state
                    .shortcut_texts
                    .get(index)
                    .map_or("", String::as_str)
                    .into(),
                error: state
                    .shortcut_errors
                    .get(index)
                    .map_or("", String::as_str)
                    .into(),
            })
            .collect();
        // Se cambian las filas sin reemplazar el modelo: así el campo conserva el foco.
        if self.shortcuts.row_count() == rows.len() {
            for (index, row) in rows.into_iter().enumerate() {
                self.shortcuts.set_row_data(index, row);
            }
        } else {
            self.shortcuts.set_vec(rows);
        }
    }

    fn set_shortcuts_message(&self, text: &str) {
        self.ui.set_shortcuts_message(text.into());
        self.ui.set_shortcuts_message_is_error(false);
    }

    /// El usuario escribió el atajo o lo quitó (texto vacío).
    fn edit_shortcut(&self, index: i32, text: &str) {
        let Ok(index) = usize::try_from(index) else {
            return;
        };
        {
            let mut state = self.state.borrow_mut();
            if let Some(slot) = state.shortcut_texts.get_mut(index) {
                *slot = text.to_owned();
            }
            // Todos: un «Ya se usa en…» de otra fila puede haber dejado de ser cierto.
            state.shortcut_errors.fill(String::new());
        }
        self.set_shortcuts_message("");
        self.show_shortcuts();
    }

    fn record_shortcut(&self, index: i32) {
        let Ok(index_usize) = usize::try_from(index) else {
            return;
        };
        {
            let mut state = self.state.borrow_mut();
            state.recording = Some(index_usize);
            state.hotkeys_suspended = true;
        }
        crate::hotkeys::suspend();
        self.set_shortcuts_message("");
        self.ui.set_held_keys("".into());
        self.ui.set_recording_index(index);
    }

    /// Una tecla cambió en el campo de un atajo: si la combinación está completa, queda elegida.
    fn shortcut_key_changed(&self, pressed: bool) {
        let held = HeldKeys::read();
        let recording = self.state.borrow().recording;
        let Some(index) = recording else {
            // Los atajos vuelven al soltar todo: registrados antes, la repetición de las teclas que
            // siguen pulsadas podría dispararlos.
            if held.is_empty() {
                self.stop_recording();
            }
            return;
        };
        // Solo al pulsar: al soltar quedan combinaciones a medias.
        let Some(shortcut) = held.shortcut().filter(|_| pressed) else {
            self.ui.set_held_keys(held.modifiers_text().into());
            return;
        };
        let check = {
            let mut state = self.state.borrow_mut();
            state.recording = None;
            if let Some(slot) = state.shortcut_texts.get_mut(index) {
                *slot = shortcut;
            }
            let check = validate_shortcuts(&shortcut_labels(), &state.shortcut_texts);
            state.shortcut_errors.clone_from(&check.errors);
            check
        };
        self.ui.set_recording_index(-1);
        if check.is_ok() {
            self.set_shortcuts_message(&tr("Falta guardar los cambios."));
        }
        self.show_shortcuts();
    }

    /// Termina la grabación, si la hay, y vuelve a registrar los atajos guardados.
    fn stop_recording(&self) {
        {
            let mut state = self.state.borrow_mut();
            state.recording = None;
            if !std::mem::take(&mut state.hotkeys_suspended) {
                return;
            }
        }
        self.ui.set_recording_index(-1);
        crate::hotkeys::reload();
    }

    fn save_shortcuts(&self) {
        self.stop_recording();
        let texts = self.state.borrow().shortcut_texts.clone();
        let check = validate_shortcuts(&shortcut_labels(), &texts);
        if !check.is_ok() {
            self.state.borrow_mut().shortcut_errors = check.errors;
            self.ui
                .set_shortcuts_message(tr("Revisa los atajos marcados.").into());
            self.ui.set_shortcuts_message_is_error(true);
            self.show_shortcuts();
            return;
        }
        let new = shortcuts_from_list(&check.canonical);
        let changed = app::core().config().shortcuts != new;
        match app::core().update_config(|config| config.shortcuts = new) {
            Ok(()) => {
                let mut unregistered = crate::hotkeys::Unregistered::default();
                if changed {
                    unregistered = crate::hotkeys::reload();
                    super::main_window::config_changed();
                }
                let mut state = self.state.borrow_mut();
                state.shortcut_texts = check.canonical;
                state.shortcut_errors = vec![String::new(); SHORTCUT_COUNT];
                drop(state);
                let message = saved_shortcuts_message(&unregistered);
                self.ui
                    .set_shortcuts_message_is_error(!unregistered.is_empty());
                self.ui.set_shortcuts_message(message.into());
            }
            Err(error) => {
                self.ui.set_shortcuts_message(save_failed(&error).into());
                self.ui.set_shortcuts_message_is_error(true);
            }
        }
        self.show_shortcuts();
    }

    fn reset_shortcuts(&self) {
        self.stop_recording();
        let mut state = self.state.borrow_mut();
        state.shortcut_texts = shortcut_list(&Shortcuts::default());
        state.shortcut_errors = vec![String::new(); SHORTCUT_COUNT];
        drop(state);
        self.ui
            .set_shortcuts_message(tr("Valores por defecto puestos; falta guardar.").into());
        self.ui.set_shortcuts_message_is_error(false);
        self.show_shortcuts();
    }
}

/// Después de cambiar el tema, las demás ventanas abiertas lo siguen.
fn refresh_all_themes() {
    refresh_theme();
    super::history::refresh_theme();
    super::about::refresh_theme();
}

fn lang_index(lang: Lang) -> i32 {
    i32::try_from(lang_position(lang)).unwrap_or(0)
}

fn lang_at(index: i32) -> Lang {
    usize::try_from(index)
        .ok()
        .and_then(|index| langs_in_order().get(index))
        .copied()
        .unwrap_or(Lang::Spanish)
}

/// Aviso de que un cambio no se pudo guardar, con el motivo.
fn save_failed(error: &anyhow::Error) -> String {
    tr_args("No se pudo guardar: {}", &[&format!("{error:#}")])
}

/// Aviso de un servicio no oficial; vacío para los demás.
fn service_note(provider_id: &str) -> String {
    if UNOFFICIAL_SERVICES.contains(&provider_id) {
        tr("Servicio no oficial: no tiene una API pública y puede dejar de funcionar sin aviso.")
    } else {
        String::new()
    }
}

fn shortcut_list(shortcuts: &Shortcuts) -> Vec<String> {
    vec![
        shortcuts.open_window.clone(),
        shortcuts.translate_selection.clone(),
        shortcuts.ocr_capture.clone(),
    ]
}

fn shortcuts_from_list(list: &[String]) -> Shortcuts {
    let get = |index: usize| list.get(index).cloned().unwrap_or_default();
    Shortcuts {
        open_window: get(0),
        translate_selection: get(1),
        ocr_capture: get(2),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use nawisimi_core::settings_schema::SettingsField;

    use super::*;

    fn text(value: &str) -> String {
        value.to_owned()
    }

    // --- fuente y tamaño del texto ---

    #[test]
    fn text_sizes_match_their_position() {
        for (index, size) in TEXT_SIZES.into_iter().enumerate() {
            let index = i32::try_from(index).unwrap();
            assert_eq!(text_size_index(size), index);
            assert_eq!(text_size_at(index), size);
        }
        assert_eq!(text_size_at(text_size_index(15)), DEFAULT_TEXT_SIZE);
        assert_eq!(text_size_at(-1), DEFAULT_TEXT_SIZE);
        assert_eq!(text_size_at(99), DEFAULT_TEXT_SIZE);
    }

    #[test]
    fn the_font_list_starts_with_the_default_one() {
        let families = [text("Arial"), text("Georgia")];
        assert_eq!(font_index(None, &families), 0);
        assert_eq!(font_index(Some("Georgia"), &families), 2);
        // Ya no está instalada.
        assert_eq!(font_index(Some("Otra"), &families), 0);

        let current = Some(text("Otra"));
        assert_eq!(font_at(0, &families, current.clone()), None);
        assert_eq!(font_at(2, &families, None), Some(text("Georgia")));
        assert_eq!(font_at(-1, &families, None), None);
        assert_eq!(font_at(3, &families, None), None);
        // Sin lista, guardar no borra la fuente que ya estaba.
        assert_eq!(font_at(0, &[], current.clone()), current);
    }

    // --- proxy y URL ---

    #[test]
    fn empty_proxy_means_no_proxy() {
        assert_eq!(validate_proxy(""), Ok(None));
        assert_eq!(validate_proxy("   "), Ok(None));
    }

    #[test]
    fn accepts_http_https_and_socks5_proxies() {
        for proxy in [
            "http://127.0.0.1:8080",
            "https://proxy.example.com",
            "socks5://localhost:1080",
            "HTTP://Proxy.Example.com:3128/",
            "http://[::1]:8080",
        ] {
            assert_eq!(validate_proxy(proxy), Ok(Some(proxy.to_owned())), "{proxy}");
        }
        assert_eq!(
            validate_proxy("  http://p.example.com:80  "),
            Ok(Some(text("http://p.example.com:80")))
        );
    }

    #[test]
    fn rejects_malformed_proxies() {
        for proxy in [
            "127.0.0.1:8080",
            "ftp://proxy.example.com",
            "http://",
            "http://:8080",
            "http://host:0",
            "http://host:99999",
            "http://host:abc",
            "http://exa mple.com",
            "http://::1",
            "http://[::1",
            "socks4://host:1080",
        ] {
            assert!(validate_proxy(proxy).is_err(), "{proxy}");
        }
    }

    #[test]
    fn proxy_cannot_carry_credentials_and_errors_do_not_echo_them() {
        let error = validate_proxy("http://usuario:secreto@proxy.example.com:8080").unwrap_err();
        assert!(error.contains("usuario y la clave"));
        assert!(!error.contains("secreto"));
    }

    #[test]
    fn service_urls_allow_http_and_https_only() {
        assert!(validate_url("https://api.example.com/v1", &["http", "https"]).is_ok());
        assert!(validate_url("http://localhost:11434/v1", &["http", "https"]).is_ok());
        assert!(validate_url("socks5://host", &["http", "https"]).is_err());
        assert!(validate_url("api.example.com", &["http", "https"]).is_err());
    }

    #[test]
    fn service_urls_cannot_carry_credentials_and_errors_do_not_echo_them() {
        for url in [
            "https://usuario:secreto@api.example.com/v1",
            "http://secreto@localhost:11434",
        ] {
            let error = validate_url(url, &["http", "https"]).unwrap_err();
            assert!(error.contains("usuario y la clave"), "{error}");
            assert!(!error.contains("secreto"), "{error}");
        }
        // Una arroba en la ruta o la consulta no es un usuario.
        assert!(validate_url("https://api.example.com/v1?mail=a@b", &["http", "https"]).is_ok());
    }

    #[test]
    fn json_fields_must_be_objects() {
        assert!(is_json_object(r#"{"thinking": {"type": "disabled"}}"#));
        assert!(is_json_object("{}"));
        for bad in ["{thinking: false}", "[1]", "3", "\"texto\"", "{"] {
            assert!(!is_json_object(bad), "{bad}");
        }
    }

    // --- atajos ---

    #[test]
    fn saved_message_names_the_shortcuts_that_failed() {
        use crate::hotkeys::Unregistered;
        assert_eq!(
            saved_shortcuts_message(&Unregistered::default()),
            "Guardado."
        );
        let one = Unregistered {
            shortcuts: vec!["Alt+T".into()],
            listener_failed: false,
        };
        assert!(saved_shortcuts_message(&one).contains("Alt+T"));
        let two = Unregistered {
            shortcuts: vec!["Alt+T".into(), "Ctrl+Q".into()],
            listener_failed: false,
        };
        let message = saved_shortcuts_message(&two);
        assert!(message.starts_with("Guardado, pero estos atajos ya los usa otra app: "));
        assert!(message.contains("Alt+T, Ctrl+Q"));
        let dead = Unregistered {
            shortcuts: Vec::new(),
            listener_failed: true,
        };
        assert!(!dead.is_empty());
        assert!(saved_shortcuts_message(&dead).contains("escucha"));
    }

    fn labels() -> [&'static str; 3] {
        ["Abrir", "Selección", "OCR"]
    }

    #[test]
    fn default_shortcuts_are_valid_and_unchanged() {
        let defaults = shortcut_list(&Shortcuts::default());
        let check = validate_shortcuts(&labels(), &defaults);
        assert!(check.is_ok(), "{check:?}");
        assert_eq!(check.canonical, defaults);
    }

    #[test]
    fn shortcuts_are_normalized() {
        let check = validate_shortcuts(
            &labels(),
            &[text("shift + alt + t"), text("ctrl+f5"), text("win+SPACE")],
        );
        assert!(check.is_ok(), "{check:?}");
        assert_eq!(check.canonical, ["Alt+Shift+T", "Ctrl+F5", "Win+Space"]);
    }

    #[test]
    fn empty_shortcuts_are_allowed_and_may_repeat() {
        let check = validate_shortcuts(&labels(), &[text(""), text(""), text("Alt+T")]);
        assert!(check.is_ok(), "{check:?}");
    }

    #[test]
    fn invalid_shortcuts_get_a_readable_error() {
        let check = validate_shortcuts(&labels(), &[text("T"), text("Alt+"), text("Alt+Shift+ñ")]);
        assert!(
            check
                .errors
                .iter()
                .all(|e| e.contains("Combinación no válida"))
        );
    }

    #[test]
    fn duplicates_are_reported_on_the_later_one_even_when_written_differently() {
        let check = validate_shortcuts(
            &labels(),
            &[text("Alt+Shift+T"), text("shift+ALT+t"), text("Alt+T")],
        );
        assert!(!check.is_ok());
        assert_eq!(check.errors[0], "");
        assert!(check.errors[1].contains("«Abrir»"), "{:?}", check.errors);
        assert_eq!(check.errors[2], "");
    }

    #[test]
    fn shortcuts_round_trip_through_the_list() {
        let shortcuts = Shortcuts::default();
        assert_eq!(shortcuts_from_list(&shortcut_list(&shortcuts)), shortcuts);
    }

    // --- lista de servicios ---

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|id| (*id).to_owned()).collect()
    }

    fn services(order: &[&str], enabled: &[&str]) -> AppConfig {
        AppConfig {
            provider_order: ids(order),
            enabled_providers: ids(enabled),
            ..AppConfig::default()
        }
    }

    /// Los servicios de la lista; los activos llevan `*`.
    fn shown(config: &AppConfig, all: &[&str]) -> Vec<String> {
        ordered_services(config, all)
            .into_iter()
            .map(|entry| format!("{}{}", entry.id, if entry.enabled { "*" } else { "" }))
            .collect()
    }

    #[test]
    fn without_a_saved_order_the_enabled_services_come_first() {
        let config = services(&[], &["c", "a"]);
        assert_eq!(shown(&config, &["a", "b", "c"]), ["c*", "a*", "b"]);
    }

    #[test]
    fn toggling_a_service_does_not_move_it() {
        let all = ["a", "b", "c", "d"];
        let mut config = services(&[], &["a"]);
        set_enabled(&mut config, "d", true, &all);
        assert_eq!(shown(&config, &all), ["a*", "b", "c", "d*"]);
        set_enabled(&mut config, "b", true, &all);
        assert_eq!(shown(&config, &all), ["a*", "b*", "c", "d*"]);
        // La ventana principal muestra los activos en el mismo orden que la lista.
        assert_eq!(config.enabled_providers, ids(&["a", "b", "d"]));
        set_enabled(&mut config, "a", false, &all);
        assert_eq!(shown(&config, &all), ["a", "b*", "c", "d*"]);
        assert_eq!(config.enabled_providers, ids(&["b", "d"]));
    }

    #[test]
    fn any_service_moves_one_place_and_stops_at_the_edges() {
        let all = ["a", "b", "c"];
        let mut config = services(&[], &["a", "c"]);
        assert_eq!(shown(&config, &all), ["a*", "c*", "b"]);
        assert!(move_service(&mut config, "b", -1, &all));
        assert_eq!(shown(&config, &all), ["a*", "b", "c*"]);
        assert!(move_service(&mut config, "c", -1, &all));
        assert!(move_service(&mut config, "c", -1, &all));
        assert_eq!(shown(&config, &all), ["c*", "a*", "b"]);
        assert_eq!(config.enabled_providers, ids(&["c", "a"]));
        assert!(!move_service(&mut config, "c", -1, &all));
        assert!(!move_service(&mut config, "b", 1, &all));
        assert!(!move_service(&mut config, "no-esta", 1, &all));
    }

    #[test]
    fn unknown_ids_are_not_listed_but_stay_enabled() {
        let all = ["a", "b"];
        let mut config = services(&["fantasma", "b", "b"], &["fantasma", "a", "a"]);
        assert_eq!(shown(&config, &all), ["b", "a*"]);
        set_enabled(&mut config, "b", true, &all);
        assert_eq!(config.enabled_providers, ids(&["b", "a", "fantasma"]));
    }

    #[test]
    fn the_order_of_the_enabled_services_wins_over_the_saved_one() {
        let config = services(&["a", "b", "c"], &["c", "a"]);
        assert_eq!(shown(&config, &["a", "b", "c"]), ["c*", "b", "a*"]);
    }

    #[test]
    fn a_service_missing_from_the_saved_order_goes_last() {
        let config = services(&["b", "a"], &["a"]);
        assert_eq!(shown(&config, &["nuevo", "a", "b"]), ["b", "a*", "nuevo"]);
    }
    // --- formulario ---

    fn field(key: &'static str, kind: FieldKind, required: bool) -> SettingsField {
        SettingsField {
            key,
            label: "Label",
            kind,
            required,
        }
    }

    fn schema() -> SettingsSchema {
        SettingsSchema {
            fields: vec![
                field(
                    "base_url",
                    FieldKind::Url {
                        default: Some("https://api.example.com".into()),
                    },
                    true,
                ),
                field("api_key", FieldKind::Secret, true),
                field("model", FieldKind::Text { default: None }, true),
                field(
                    "variant",
                    FieldKind::Select {
                        options: vec!["American".into(), "British".into()],
                        default: 0,
                    },
                    false,
                ),
                field(
                    "temperature",
                    FieldKind::Number {
                        min: 0.0,
                        max: 2.0,
                        default: 0.3,
                    },
                    false,
                ),
                field("stream", FieldKind::Toggle { default: true }, false),
            ],
        }
    }

    fn form(saved: impl IntoIterator<Item = (String, SettingValue)>) -> FormState {
        let values = SettingsValues::with_defaults(&schema(), saved);
        FormState::new("demo", String::new(), schema(), &values)
    }

    fn set_text(form: &mut FormState, key: &str, value: &str) {
        let field = form.fields.iter_mut().find(|f| f.key == key);
        if let Some(field) = field {
            field.input = Input::Text(value.to_owned());
        }
    }

    #[test]
    fn the_form_starts_from_defaults_and_never_shows_a_saved_secret() {
        let form = form([(
            "api_key".to_owned(),
            SettingValue::Text("sk-secreta".into()),
        )]);
        let secret = form.fields.iter().find(|f| f.key == "api_key");
        assert_eq!(
            secret.map(|f| f.input.clone()),
            Some(Input::Text(String::new()))
        );
        assert_eq!(secret.map(|f| f.has_secret), Some(true));
        let rows = form.rows();
        assert!(rows.iter().all(|row| !row.text.contains("sk-secreta")));
        let url = form.fields.iter().find(|f| f.key == "base_url");
        assert_eq!(
            url.map(|f| f.input.clone()),
            Some(Input::Text("https://api.example.com".into()))
        );
        let number = form.fields.iter().find(|f| f.key == "temperature");
        assert_eq!(
            number.map(|f| f.input.clone()),
            Some(Input::Text("0.3".into()))
        );
    }

    #[test]
    fn collecting_reports_missing_required_fields_without_blocking() {
        let mut form = form([]);
        let (values, missing) = form.collect().expect("todo válido");
        assert_eq!(missing, ["Label", "Label"]);
        assert_eq!(values.text("base_url"), Some("https://api.example.com"));
        assert_eq!(values.toggle("stream"), Some(true));
        assert_eq!(values.text("variant"), Some("American"));
    }

    #[test]
    fn a_blank_secret_is_not_sent_and_is_not_missing_if_one_is_saved() {
        let mut form = form([("api_key".to_owned(), SettingValue::Text("guardada".into()))]);
        set_text(&mut form, "model", "gpt");
        let (values, missing) = form.collect().expect("todo válido");
        assert!(missing.is_empty(), "{missing:?}");
        // En blanco no viaja: `save_provider_values` conserva el guardado.
        assert_eq!(values.text("api_key"), None);
    }

    #[test]
    fn a_typed_secret_is_trimmed_and_sent() {
        let mut form = form([]);
        set_text(&mut form, "api_key", "  sk-nueva \n");
        set_text(&mut form, "model", "gpt");
        let (values, missing) = form.collect().expect("todo válido");
        assert_eq!(values.text("api_key"), Some("sk-nueva"));
        assert!(missing.is_empty());
    }

    #[test]
    fn invalid_values_block_saving_and_mark_their_field_without_echoing_them() {
        let mut form = form([]);
        set_text(&mut form, "base_url", "no es una url con sk-clave");
        set_text(&mut form, "temperature", "5");
        assert!(form.collect().is_none());
        let errors: Vec<&str> = form.fields.iter().map(|f| f.error.as_str()).collect();
        assert!(errors[0].contains("espacios"));
        assert!(errors[4].contains("entre 0 y 2"));
        assert!(errors.iter().all(|e| !e.contains("sk-clave")));
    }

    #[test]
    fn numbers_accept_a_decimal_comma_and_respect_the_range() {
        assert_eq!(parse_number("0,7", 0.0, 2.0), Some(0.7));
        assert_eq!(parse_number(" 2 ", 0.0, 2.0), Some(2.0));
        assert_eq!(parse_number("2.1", 0.0, 2.0), None);
        assert_eq!(parse_number("-1", 0.0, 2.0), None);
        assert_eq!(parse_number("abc", 0.0, 2.0), None);
        assert_eq!(parse_number("NaN", 0.0, 2.0), None);
        assert_eq!(format_number(2.0), "2");
        assert_eq!(format_number(0.3), "0.3");
    }

    #[test]
    fn select_and_toggle_values_are_collected() {
        let mut form = form([]);
        set_text(&mut form, "api_key", "k");
        set_text(&mut form, "model", "m");
        for field in &mut form.fields {
            match field.key {
                "variant" => field.input = Input::Select(1),
                "stream" => field.input = Input::Toggle(false),
                _ => {}
            }
        }
        let (values, _) = form.collect().expect("todo válido");
        assert_eq!(values.text("variant"), Some("British"));
        assert_eq!(values.toggle("stream"), Some(false));
    }

    // --- datos ---

    #[test]
    fn every_language_has_a_name_and_a_position_in_each_ui_language() {
        for lang_in_ui in [UiLang::Spanish, UiLang::English] {
            i18n::with_lang(lang_in_ui, || {
                assert_eq!(langs_in_order().len(), Lang::ALL.len());
                for lang in Lang::ALL {
                    assert!(langs_in_order().contains(&lang));
                    assert!(!lang_name(lang).is_empty());
                    assert_eq!(lang_at(lang_index(lang)), lang);
                }
            });
        }
    }

    #[test]
    fn every_schema_label_has_a_spanish_translation() {
        let translators = registry::translate_descriptors();
        let voices = registry::tts_descriptors();
        let schemas = translators
            .iter()
            .map(|d| (d.id, (d.settings_schema)()))
            .chain(voices.iter().map(|d| (d.id, (d.settings_schema)())));
        for (id, schema) in schemas {
            for field in schema.fields {
                assert_ne!(
                    field_label(field.label),
                    field.label,
                    "falta traducir «{}» de {id}",
                    field.label
                );
                // En inglés se muestra la etiqueta del esquema, sin pasar por la tabla.
                i18n::with_lang(UiLang::English, || {
                    assert_eq!(field_label(field.label), field.label);
                });
            }
        }
    }

    #[test]
    fn theme_list_covers_every_mode() {
        for mode in [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark] {
            assert!(THEMES.contains(&mode));
        }
    }

    #[test]
    fn the_size_selector_follows_the_list_of_sizes() {
        // El orden del selector de settings-window.slint: 100 %, 115 %, 125 % y 150 %.
        assert_eq!(UI_SCALES, [100, 115, 125, 150]);
        for (index, percent) in UI_SCALES.into_iter().enumerate() {
            let index = i32::try_from(index).unwrap();
            assert_eq!(ui_scale_index(percent), index);
            assert_eq!(ui_scale_at(index), percent);
        }
        // Lo que no está en la lista cae en 115 %, que es la posición 1.
        assert_eq!(ui_scale_index(130), 1);
        assert_eq!(ui_scale_at(-1), DEFAULT_UI_SCALE);
        assert_eq!(ui_scale_at(4), DEFAULT_UI_SCALE);
    }

    #[test]
    fn the_ocr_engine_selector_follows_the_list_of_engines() {
        // El orden del selector de settings-window.slint: Windows y PaddleOCR.
        assert_eq!(OCR_ENGINES, [OcrEngine::Windows, OcrEngine::Paddle]);
        for (index, engine) in OCR_ENGINES.into_iter().enumerate() {
            let index = i32::try_from(index).unwrap();
            assert_eq!(ocr_engine_index(engine), index);
            assert_eq!(ocr_engine_at(index), engine);
        }
        // Una posición inválida cae en el de por defecto: el OCR de Windows.
        assert_eq!(ocr_engine_at(-1), OcrEngine::Windows);
        assert_eq!(ocr_engine_at(2), OcrEngine::Windows);
        assert_eq!(OcrEngine::default(), OcrEngine::Windows);
    }

    #[test]
    fn the_ocr_engine_note_says_why_paddle_cannot_run() {
        assert_eq!(ocr_engine_note(None), "");
        assert!(ocr_engine_note(Some(Unavailable::NoAvx2)).contains("AVX2"));
        assert!(ocr_engine_note(Some(Unavailable::DirectMlMissing)).contains("DirectML.dll"));
        for missing in [Unavailable::EngineMissing, Unavailable::ModelsMissing] {
            assert!(ocr_engine_note(Some(missing)).contains("nawisimi-ocr.exe"));
        }
        i18n::with_lang(UiLang::English, || {
            assert!(
                ocr_engine_note(Some(Unavailable::NoAvx2)).starts_with("PaddleOCR isn't available")
            );
        });
    }

    #[test]
    fn ui_language_list_covers_every_setting() {
        for setting in [UiLanguage::System, UiLanguage::Spanish, UiLanguage::English] {
            assert!(UI_LANGUAGES.contains(&setting));
        }
    }

    #[test]
    fn texts_built_in_rust_follow_the_interface_language() {
        assert_eq!(theme_names(), ["Sistema", "Claro", "Oscuro"]);
        assert_eq!(shortcut_labels().len(), SHORTCUT_COUNT);
        i18n::with_lang(UiLang::English, || {
            assert_eq!(theme_names(), ["System", "Light", "Dark"]);
            let labels = shortcut_labels();
            assert_eq!(labels[0], "Open the window to type");
            let error = validate_proxy("ftp://proxy.example.com").unwrap_err();
            assert_eq!(
                error,
                "The address must start with http://, https://, socks5://"
            );
            let check = validate_shortcuts(&labels, &[text("Alt+T"), text("alt+t"), text("")]);
            assert_eq!(
                check.errors[1],
                "Already used in “Open the window to type”. Choose another combination."
            );
            assert_eq!(
                saved_shortcuts_message(&crate::hotkeys::Unregistered::default()),
                "Saved."
            );
        });
    }
}
