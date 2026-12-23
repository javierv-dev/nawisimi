//! Idioma de la interfaz y traducción de los textos escritos en Rust.
//!
//! Los textos de la app están escritos en español y la frase en español es la clave de traducción
//! (decisión 0008). Los `.slint` los traduce Slint con `@tr`; los que arma Rust pasan por [`tr`] y
//! [`tr_args`], que leen el mismo `.po` incrustado en el ejecutable. Así hay un solo archivo de
//! traducción para toda la interfaz.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

use nawisimi_core::{Component, Lang, ProviderError};
use nawisimi_storage::UiLanguage;

/// Idioma en el que se muestra la interfaz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum UiLang {
    /// El idioma base: los textos del código fuente.
    Spanish = 0,
    English = 1,
}

impl UiLang {
    fn from_u8(value: u8) -> Self {
        if value == Self::English as u8 {
            Self::English
        } else {
            Self::Spanish
        }
    }

    /// Nombre de la carpeta de `lang/` y valor para `slint::select_bundled_translation`: Slint
    /// muestra el texto original (el español) con una cadena vacía.
    fn bundle_name(self) -> &'static str {
        match self {
            Self::Spanish => "",
            Self::English => "en",
        }
    }
}

/// Idioma actual de los textos de Rust. Lo leen también los hilos de tokio (por ejemplo, el
/// mensaje de una voz que falla), por eso es atómico.
static CURRENT: AtomicU8 = AtomicU8::new(UiLang::Spanish as u8);

#[cfg(test)]
thread_local! {
    // Las pruebas corren en paralelo y comparten `CURRENT`: una que cambie el idioma haría fallar a
    // las demás. Esta variable lo cambia solo en el hilo de la prueba.
    static TEST_LANG: std::cell::Cell<Option<UiLang>> = const { std::cell::Cell::new(None) };
}

/// Idioma en el que se muestra la interfaz ahora.
pub fn current() -> UiLang {
    #[cfg(test)]
    if let Some(lang) = TEST_LANG.with(std::cell::Cell::get) {
        return lang;
    }
    UiLang::from_u8(CURRENT.load(Ordering::Relaxed))
}

/// Ejecuta `action` con `lang` como idioma, solo en el hilo actual (para las pruebas).
#[cfg(test)]
pub(crate) fn with_lang<R>(lang: UiLang, action: impl FnOnce() -> R) -> R {
    let previous = TEST_LANG.with(|cell| cell.replace(Some(lang)));
    let result = action();
    TEST_LANG.with(|cell| cell.set(previous));
    result
}

/// Idioma que corresponde a lo elegido en la configuración. Con «según Windows», español si la
/// interfaz de Windows está en español y, si no, inglés.
pub fn resolve(setting: UiLanguage) -> UiLang {
    resolve_with(
        setting,
        nawisimi_platform_windows::locale::system_ui_is_spanish,
    )
}

fn resolve_with(setting: UiLanguage, system_is_spanish: impl FnOnce() -> bool) -> UiLang {
    match setting {
        UiLanguage::Spanish => UiLang::Spanish,
        UiLanguage::English => UiLang::English,
        UiLanguage::System if system_is_spanish() => UiLang::Spanish,
        UiLanguage::System => UiLang::English,
    }
}

/// Cambia el idioma de los textos de Rust y el de los de Slint. Slint solo acepta la elección
/// cuando ya existe un componente, así que se llama después de crear el primero (la ventana
/// principal) y antes de mostrar nada.
pub fn apply(lang: UiLang) {
    CURRENT.store(lang as u8, Ordering::Relaxed);
    if let Err(error) = slint::select_bundled_translation(lang.bundle_name()) {
        // Los textos de Slint quedan en el idioma anterior; los de Rust ya cambiaron.
        tracing::warn!("no se pudo elegir el idioma de la interfaz en Slint: {error}");
    }
}

// --- Traducción ----------------------------------------------------------------------------

/// Traducción al inglés, incrustada en el ejecutable.
const ENGLISH_PO: &str = include_str!("../lang/en/LC_MESSAGES/nawisimi.po");

/// Traduce `text` (la frase en español) al idioma actual. Si no hay traducción, o el idioma es el
/// español, devuelve el mismo texto.
pub fn tr(text: &str) -> String {
    translate(current(), text)
}

/// Como [`tr`], pero con datos: traduce `text` y después reemplaza cada `{}`, en orden, por los
/// `args` (también vale `{0}`, `{1}`… para repetirlos o cambiar su orden en una traducción).
/// Los datos nunca se pegan a mano: el orden de las palabras cambia entre idiomas.
pub fn tr_args(text: &str, args: &[&dyn Display]) -> String {
    fill(&tr(text), args)
}

fn translate(lang: UiLang, text: &str) -> String {
    let translated = match lang {
        UiLang::Spanish => None,
        UiLang::English => english().get(text),
    };
    translated.unwrap_or(text).to_owned()
}

fn english() -> &'static Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG.get_or_init(|| Catalog::parse(ENGLISH_PO))
}

/// Reemplaza los `{}` y `{N}` de `template`. Una llave que no es un marcador (`{source}`) queda
/// como está, igual que un marcador sin dato.
fn fill(template: &str, args: &[&dyn Display]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut next = 0;
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else {
            // Una llave sin cerrar es texto.
            out.push_str(&rest[start..]);
            return out;
        };
        let name = &after[..end];
        let index = if name.is_empty() {
            let index = next;
            next += 1;
            Some(index)
        } else {
            name.parse::<usize>().ok()
        };
        match index.and_then(|index| args.get(index)) {
            Some(arg) => out.push_str(&arg.to_string()),
            None => {
                out.push('{');
                out.push_str(name);
                out.push('}');
            }
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

/// «0,6» en español y «0.6» en inglés: el separador decimal de cada idioma.
pub fn localize_decimal(number: &str) -> String {
    match current() {
        UiLang::Spanish => number.replace('.', ","),
        UiLang::English => number.to_owned(),
    }
}

/// Pone en mayúscula la primera letra.
pub fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

// --- Errores de los proveedores ---------------------------------------------------------------

/// Texto para el usuario de un error de proveedor, en el idioma actual. Los mensajes fijos de
/// los proveedores (escritos en español en sus crates) y los que llevan un dato en medio se
/// buscan en el `.po` (ver [`provider_detail`]); los datos que traen el servicio o el sistema se
/// muestran tal cual.
pub fn error_text(error: &ProviderError) -> String {
    match error {
        ProviderError::Config(detail) => {
            tr_args("Configuración inválida: {}", &[&provider_detail(detail)])
        }
        ProviderError::Network(detail) => tr_args("Error de red: {}", &[&provider_detail(detail)]),
        ProviderError::Auth => tr("El servicio rechazó la API key"),
        ProviderError::RateLimited => tr("Se alcanzó el límite de uso del servicio"),
        ProviderError::Api { status, message } => tr_args(
            "El servicio respondió {}: {}",
            &[status, &provider_detail(message)],
        ),
        ProviderError::InvalidResponse(detail) => {
            tr_args("Respuesta inválida: {}", &[&provider_detail(detail)])
        }
        ProviderError::UnsupportedLang(lang) => {
            tr_args("El servicio no admite el idioma «{}»", &[lang])
        }
        ProviderError::NotInstalled { component, lang } => not_installed_text(*component, *lang),
        ProviderError::ImageTooLarge { max } => {
            tr_args("La imagen supera {} píxeles por lado", &[max])
        }
        ProviderError::System(detail) => {
            tr_args("Error del sistema: {}", &[&provider_detail(detail)])
        }
    }
}

/// Mensajes de proveedores y del sistema que llevan un dato en medio (`{}`): no se encuentran
/// enteros en el `.po`, así que se reconoce la plantilla, se traduce y se conserva el dato. Cada
/// plantilla es una entrada del `.po` y debe llevar tantos `{}` como su traducción. Una prueba
/// compara esta lista con los `format!` de los crates de proveedores.
pub(crate) const PROVIDER_TEMPLATES: &[&str] = &[
    "faltan campos obligatorios: {}",
    "«{}» no es una URL http o https válida",
    "el servicio no devolvió JSON válido (línea {}, columna {})",
    "mensaje de texto con ruta desconocida «{}»",
    "el servicio cerró la conexión antes de enviar audio (código {})",
    "el servicio cerró la conexión antes de terminar el audio (código {})",
    "se agotó el tiempo de espera: {}",
    "no se pudo reproducir el audio: {}",
    "se leyeron {} de {} bytes de audio",
    "falló la tarea de la voz: {}",
    "falló la tarea del OCR: {}",
    "imagen de {}x{} con {} bytes",
    "falló PaddleOCR: {}",
    "no se pudo iniciar el motor de PaddleOCR: {}",
];

/// Traduce el detalle de un error de proveedor: el mensaje fijo, o una plantilla de
/// [`PROVIDER_TEMPLATES`] con su dato. Lo que no reconoce (lo que dice el servicio o el sistema)
/// pasa tal cual.
pub fn provider_detail(detail: &str) -> String {
    for template in PROVIDER_TEMPLATES {
        if let Some(data) = match_template(template, detail) {
            let args: Vec<&dyn Display> = data.iter().map(|part| part as &dyn Display).collect();
            return tr_args(template, &args);
        }
    }
    tr(detail)
}

/// Los datos que `text` pone en los `{}` de `template`, o `None` si `text` no sigue la plantilla.
fn match_template<'a>(template: &str, text: &'a str) -> Option<Vec<&'a str>> {
    let mut pieces = template.split("{}");
    let mut rest = text.strip_prefix(pieces.next()?)?;
    let pieces: Vec<&str> = pieces.collect();
    if pieces.is_empty() {
        // Sin `{}` es un mensaje fijo, no una plantilla.
        return None;
    }
    let mut data = Vec::with_capacity(pieces.len());
    for (index, piece) in pieces.iter().enumerate() {
        // Lo que sigue al último `{}` debe cerrar el texto; los demás, aparecer en orden.
        let end = if index + 1 == pieces.len() {
            rest.strip_suffix(piece)?.len()
        } else {
            rest.find(piece)?
        };
        data.push(&rest[..end]);
        rest = &rest[end + piece.len()..];
    }
    Some(data)
}

fn not_installed_text(component: Component, lang: Option<Lang>) -> String {
    match (component, lang) {
        (Component::OcrLanguage, Some(lang)) => tr_args(
            "Falta el paquete de OCR de Windows para «{}»; agrégalo en Configuración > Hora e idioma > Idioma",
            &[&lang],
        ),
        (Component::OcrLanguage, None) => tr(
            "Falta el paquete de OCR de Windows; agrégalo en Configuración > Hora e idioma > Idioma",
        ),
        (Component::Voice, Some(lang)) => tr_args(
            "Falta una voz de Windows para «{}»; agrégala en Configuración > Hora e idioma > Voz",
            &[&lang],
        ),
        (Component::Voice, None) => {
            tr("Falta una voz de Windows; agrégala en Configuración > Hora e idioma > Voz")
        }
    }
}

// --- Lectura del .po -------------------------------------------------------------------------

/// Una entrada de un archivo `.po` (gettext).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct PoEntry {
    /// `msgctxt`: separa frases iguales con sentidos distintos.
    pub context: Option<String>,
    pub id: String,
    /// `msgid_plural`.
    pub plural: Option<String>,
    /// `msgstr`, o `msgstr[0]`, `msgstr[1]`… si hay plural. Vacío = sin traducir.
    pub strings: Vec<String>,
    /// Marcada `#, fuzzy`: la traducción es dudosa y no se usa.
    pub fuzzy: bool,
}

#[derive(Clone, Copy)]
enum Field {
    Context,
    Id,
    Plural,
    Str(usize),
}

/// Lee un `.po`. Es tolerante: una línea que no entiende se ignora. La entrada con `msgid ""` es
/// el encabezado del archivo; quien use el resultado debe saltarla.
pub(crate) fn parse_po(text: &str) -> Vec<PoEntry> {
    let mut entries = Vec::new();
    let mut current: Option<PoEntry> = None;
    let mut field = None;
    let mut fuzzy = false;

    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            entries.extend(current.take());
            field = None;
        } else if line.starts_with("#~") {
            // Entrada obsoleta: ya no se usa.
        } else if line.starts_with('#') {
            // Los comentarios de la entrada siguiente pueden llegar sin línea en blanco antes.
            if matches!(field, Some(Field::Str(_))) {
                entries.extend(current.take());
                field = None;
            }
            if let Some(flags) = line.strip_prefix("#,")
                && flags.split(',').any(|flag| flag.trim() == "fuzzy")
            {
                fuzzy = true;
            }
        } else if let Some(rest) = line.strip_prefix("msgctxt") {
            entries.extend(current.take());
            current = Some(PoEntry {
                context: Some(String::new()),
                fuzzy: std::mem::take(&mut fuzzy),
                ..PoEntry::default()
            });
            field = Some(Field::Context);
            append(&mut current, field, rest);
        } else if let Some(rest) = line.strip_prefix("msgid_plural") {
            if let Some(entry) = current.as_mut() {
                entry.plural = Some(String::new());
                field = Some(Field::Plural);
                append(&mut current, field, rest);
            }
        } else if let Some(rest) = line.strip_prefix("msgid") {
            // Tras un `msgctxt` sigue la misma entrada; en cualquier otro caso empieza una nueva.
            if !matches!(field, Some(Field::Context)) {
                entries.extend(current.take());
                current = Some(PoEntry {
                    fuzzy: std::mem::take(&mut fuzzy),
                    ..PoEntry::default()
                });
            }
            field = Some(Field::Id);
            append(&mut current, field, rest);
        } else if let Some(rest) = line.strip_prefix("msgstr") {
            let (index, rest) = match rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
                Some((index, rest)) => (index.trim().parse().unwrap_or(0), rest),
                None => (0, rest),
            };
            if let Some(entry) = current.as_mut() {
                while entry.strings.len() <= index {
                    entry.strings.push(String::new());
                }
                field = Some(Field::Str(index));
                append(&mut current, field, rest);
            }
        } else if line.starts_with('"') {
            append(&mut current, field, line);
        }
    }
    entries.extend(current);
    entries
}

/// Agrega el texto entre comillas de `quoted` al campo `field` de `entry`.
fn append(entry: &mut Option<PoEntry>, field: Option<Field>, quoted: &str) {
    let (Some(entry), Some(field)) = (entry.as_mut(), field) else {
        return;
    };
    let Some(text) = unquote(quoted) else {
        return;
    };
    let target = match field {
        Field::Context => entry.context.get_or_insert_with(String::new),
        Field::Id => &mut entry.id,
        Field::Plural => entry.plural.get_or_insert_with(String::new),
        Field::Str(index) => match entry.strings.get_mut(index) {
            Some(target) => target,
            None => return,
        },
    };
    target.push_str(&text);
}

/// El contenido de una cadena entre comillas del `.po`, con sus escapes resueltos.
fn unquote(quoted: &str) -> Option<String> {
    let inner = quoted.trim().strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            // `\"`, `\\` y cualquier otro escape desconocido.
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    Some(out)
}

/// Las traducciones que usa Rust: frase en español → frase traducida.
pub(crate) struct Catalog {
    messages: HashMap<String, String>,
}

impl Catalog {
    /// Solo cuentan las entradas sin contexto ni plural (Rust no las usa), traducidas y no dudosas.
    pub(crate) fn parse(po: &str) -> Self {
        let messages = parse_po(po)
            .into_iter()
            .filter(|entry| {
                !entry.id.is_empty()
                    && !entry.fuzzy
                    && entry.context.is_none()
                    && entry.plural.is_none()
            })
            .filter_map(|entry| {
                let translated = entry.strings.into_iter().next()?;
                (!translated.is_empty()).then_some((entry.id, translated))
            })
            .collect();
        Self { messages }
    }

    pub(crate) fn get(&self, text: &str) -> Option<&str> {
        self.messages.get(text).map(String::as_str)
    }
}

#[cfg(test)]
mod tests;
