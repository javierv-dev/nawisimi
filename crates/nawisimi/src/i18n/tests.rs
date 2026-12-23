#![allow(clippy::unwrap_used)]

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use super::*;

// --- Lectura del .po --------------------------------------------------------------------------

#[test]
fn reads_simple_multiline_and_escaped_entries() {
    let entries = parse_po(
        r#"
# Un comentario
msgid "Hola"
msgstr "Hello"

msgid ""
"Una frase "
"larga"
msgstr ""
"A long "
"sentence"

msgid "Con \"comillas\", \\ y\nsalto\ttab"
msgstr "With \"quotes\", \\ and\nbreak\ttab"
"#,
    );
    assert_eq!(entries.len(), 3);
    assert_eq!(
        (entries[0].id.as_str(), entries[0].strings[0].as_str()),
        ("Hola", "Hello")
    );
    assert_eq!(entries[1].id, "Una frase larga");
    assert_eq!(entries[1].strings, ["A long sentence"]);
    assert_eq!(entries[2].id, "Con \"comillas\", \\ y\nsalto\ttab");
    assert_eq!(entries[2].strings, ["With \"quotes\", \\ and\nbreak\ttab"]);
}

#[test]
fn reads_the_header_context_plural_and_flags() {
    let entries = parse_po(
        r#"
msgid ""
msgstr ""
"Language: en\n"
"Plural-Forms: nplurals=2; plural=(n != 1);\n"

msgctxt "Archivo"
msgid "Abrir"
msgstr "Open"

#, fuzzy
msgid "Dudosa"
msgstr "Doubtful"

#: ui/x.slint:3
#, c-format, fuzzy
msgid "{n} carácter"
msgid_plural "{n} caracteres"
msgstr[0] "{n} character"
msgstr[1] "{n} characters"

#~ msgid "Vieja"
#~ msgstr "Old"
"#,
    );
    assert_eq!(entries.len(), 4, "{entries:?}");
    assert!(entries[0].id.is_empty());
    assert!(entries[0].strings[0].contains("Plural-Forms"));
    assert_eq!(entries[1].context.as_deref(), Some("Archivo"));
    assert_eq!(entries[1].id, "Abrir");
    assert!(!entries[1].fuzzy);
    assert!(entries[2].fuzzy);
    assert!(entries[3].fuzzy);
    assert_eq!(entries[3].plural.as_deref(), Some("{n} caracteres"));
    assert_eq!(entries[3].strings, ["{n} character", "{n} characters"]);
}

#[test]
fn entries_without_a_blank_line_between_them_are_split() {
    let entries = parse_po("msgid \"a\"\nmsgstr \"b\"\nmsgid \"c\"\nmsgstr \"d\"\n");
    let pairs: Vec<(&str, &str)> = entries
        .iter()
        .map(|entry| (entry.id.as_str(), entry.strings[0].as_str()))
        .collect();
    assert_eq!(pairs, [("a", "b"), ("c", "d")]);
}

#[test]
fn the_catalog_keeps_only_usable_translations() {
    let catalog = Catalog::parse(
        r#"
msgid ""
msgstr "Language: en\n"

msgid "Bien"
msgstr "Fine"

msgid "Sin traducir"
msgstr ""

#, fuzzy
msgid "Dudosa"
msgstr "Doubtful"

msgctxt "Menú"
msgid "Con contexto"
msgstr "With context"

msgid "{n} cosa"
msgid_plural "{n} cosas"
msgstr[0] "{n} thing"
msgstr[1] "{n} things"
"#,
    );
    assert_eq!(catalog.get("Bien"), Some("Fine"));
    for skipped in ["", "Sin traducir", "Dudosa", "Con contexto", "{n} cosa"] {
        assert_eq!(catalog.get(skipped), None, "{skipped}");
    }
}

#[test]
fn the_embedded_english_catalog_loads() {
    assert_eq!(english().get("Guardar"), Some("Save"));
}

// --- Traducir y rellenar -----------------------------------------------------------------------

#[test]
fn spanish_is_the_original_text() {
    assert_eq!(tr("Guardar"), "Guardar");
    assert_eq!(tr("Algo que no existe"), "Algo que no existe");
    assert_eq!(tr_args("Versión {}", &[&"1.2"]), "Versión 1.2");
}

#[test]
fn english_translates_and_falls_back_to_the_original() {
    with_lang(UiLang::English, || {
        assert_eq!(tr("Guardar"), "Save");
        assert_eq!(tr("Algo que no existe"), "Algo que no existe");
        assert_eq!(tr_args("Versión {}", &[&"1.2"]), "Version 1.2");
        assert_eq!(
            tr_args("Escribe un número entre {} y {}.", &[&0, &2]),
            "Enter a number between 0 and 2."
        );
    });
}

#[test]
fn arguments_fill_in_order_or_by_position() {
    assert_eq!(fill("{} y {}", &[&"a", &"b"]), "a y b");
    assert_eq!(
        fill("{1} antes que {0}, {0} otra vez", &[&"a", &"b"]),
        "b antes que a, a otra vez"
    );
    assert_eq!(fill("{} {0} {}", &[&"a", &"b"]), "a a b");
}

#[test]
fn braces_that_are_not_markers_stay_as_they_are() {
    assert_eq!(
        fill("usa {source} y {target}", &[&"x"]),
        "usa {source} y {target}"
    );
    assert_eq!(fill("{} y {}", &[&"a"]), "a y {}");
    assert_eq!(fill("{3}", &[&"a"]), "{3}");
    assert_eq!(fill("sin cerrar {", &[&"a"]), "sin cerrar {");
    assert_eq!(fill("sin marcadores", &[&"a"]), "sin marcadores");
    assert_eq!(fill("{} ñ «{}»", &[&1, &2]), "1 ñ «2»");
}

#[test]
fn decimals_use_the_comma_only_in_spanish() {
    assert_eq!(localize_decimal("0.6"), "0,6");
    with_lang(UiLang::English, || {
        assert_eq!(localize_decimal("0.6"), "0.6")
    });
}

#[test]
fn capitalize_handles_accents_and_empty_text() {
    assert_eq!(capitalize("él dijo"), "Él dijo");
    assert_eq!(capitalize(""), "");
}

// --- Elegir el idioma --------------------------------------------------------------------------

#[test]
fn the_setting_decides_and_system_follows_windows() {
    assert_eq!(resolve_with(UiLanguage::Spanish, || false), UiLang::Spanish);
    assert_eq!(resolve_with(UiLanguage::English, || true), UiLang::English);
    assert_eq!(resolve_with(UiLanguage::System, || true), UiLang::Spanish);
    assert_eq!(resolve_with(UiLanguage::System, || false), UiLang::English);
}

#[test]
fn the_bundle_names_match_the_folders_of_lang() {
    assert_eq!(UiLang::Spanish.bundle_name(), "");
    assert_eq!(UiLang::English.bundle_name(), "en");
    assert!(lang_dir().join("en/LC_MESSAGES/nawisimi.po").is_file());
}

// --- Errores de proveedores --------------------------------------------------------------------

fn every_error() -> Vec<ProviderError> {
    vec![
        ProviderError::Config("falta la API key".into()),
        ProviderError::Network("offline".into()),
        ProviderError::Auth,
        ProviderError::RateLimited,
        ProviderError::Api {
            status: 503,
            message: "busy".into(),
        },
        ProviderError::InvalidResponse("la respuesta no es una lista".into()),
        ProviderError::UnsupportedLang(Lang::Thai),
        ProviderError::NotInstalled {
            component: Component::OcrLanguage,
            lang: Some(Lang::French),
        },
        ProviderError::NotInstalled {
            component: Component::OcrLanguage,
            lang: None,
        },
        ProviderError::NotInstalled {
            component: Component::Voice,
            lang: Some(Lang::English),
        },
        ProviderError::NotInstalled {
            component: Component::Voice,
            lang: None,
        },
        ProviderError::ImageTooLarge { max: 4096 },
        ProviderError::System("failure".into()),
    ]
}

#[test]
fn in_spanish_the_text_is_the_message_of_the_error_with_a_capital() {
    for error in every_error() {
        assert_eq!(
            error_text(&error),
            capitalize(&error.to_string()),
            "{error:?}"
        );
    }
}

#[test]
fn in_english_no_known_message_is_left_in_spanish() {
    with_lang(UiLang::English, || {
        for error in every_error() {
            let text = error_text(&error);
            assert!(
                !text.chars().any(|c| "áéíóúñ¿¡«»".contains(c))
                    && !text.to_lowercase().contains("falta"),
                "{text}"
            );
        }
        assert_eq!(
            error_text(&ProviderError::Config("falta la API key".into())),
            "Invalid configuration: the API key is missing"
        );
        assert_eq!(
            error_text(&ProviderError::NotInstalled {
                component: Component::Voice,
                lang: Some(Lang::English),
            }),
            "A Windows voice for “en” is missing; add it in Settings > Time & language > Speech"
        );
    });
}

#[test]
fn provider_details_with_data_in_the_middle_are_translated() {
    assert_eq!(
        provider_detail("faltan campos obligatorios: API key, Model"),
        "faltan campos obligatorios: API key, Model"
    );
    assert_eq!(
        provider_detail("«base_url» no es una URL http o https válida"),
        "«base_url» no es una URL http o https válida"
    );
    with_lang(UiLang::English, || {
        assert_eq!(
            provider_detail("faltan campos obligatorios: API key, Model"),
            "required fields are missing: API key, Model"
        );
        assert_eq!(
            provider_detail("«base_url» no es una URL http o https válida"),
            "“base_url” is not a valid http or https URL"
        );
        // Lo que no se conoce pasa tal cual.
        assert_eq!(provider_detail("algo nuevo"), "algo nuevo");
    });
}

#[test]
fn templates_find_the_data_in_the_middle_of_a_message() {
    assert_eq!(
        match_template("a {} b {} c", "a 1 b 2 c"),
        Some(vec!["1", "2"])
    );
    assert_eq!(
        match_template("imagen de {}x{} con {} bytes", "imagen de 3x4 con 48 bytes"),
        Some(vec!["3", "4", "48"])
    );
    assert_eq!(match_template("fin {}", "fin "), Some(vec![""]));
    assert_eq!(match_template("a {} b", "a 1 c"), None);
    assert_eq!(match_template("a {} b", "x 1 b"), None);
    assert_eq!(match_template("fijo", "fijo"), None);
}

/// El texto de una plantilla con un dato reconocible en cada `{}`.
fn sample_of(template: &str) -> String {
    let mut sample = String::new();
    for (index, piece) in template.split("{}").enumerate() {
        if index > 0 {
            sample.push_str(&format!("{}{}", 9 - index, index));
        }
        sample.push_str(piece);
    }
    sample
}

fn has_spanish_letters(text: &str) -> bool {
    text.chars().any(|c| "áéíóúñ¿¡«»".contains(c))
}

#[test]
fn every_template_is_translated_and_keeps_its_data() {
    for template in PROVIDER_TEMPLATES {
        let sample = sample_of(template);
        // En español el mensaje queda como lo escribió el proveedor.
        assert_eq!(provider_detail(&sample), sample, "{template}");
        with_lang(UiLang::English, || {
            let translated = provider_detail(&sample);
            assert_ne!(translated, sample, "{template}");
            assert!(!has_spanish_letters(&translated), "{translated}");
            // Cada dato sigue en el texto.
            for index in 1..template.matches("{}").count() + 1 {
                let data = format!("{}{}", 9 - index, index);
                assert!(translated.contains(&data), "{template} -> {translated}");
            }
        });
    }
}

#[test]
fn every_fixed_provider_message_is_translated() {
    with_lang(UiLang::English, || {
        for message in PROVIDER_MESSAGES {
            let translated = provider_detail(message);
            assert_ne!(translated, *message);
            assert!(!has_spanish_letters(&translated), "{translated}");
        }
    });
}

#[test]
fn network_and_service_messages_are_translated_too() {
    with_lang(UiLang::English, || {
        assert_eq!(
            error_text(&ProviderError::Network(
                "tiempo de espera agotado al conectar".into()
            )),
            "Network error: timed out while connecting"
        );
        assert_eq!(
            error_text(&ProviderError::Network(
                "se agotó el tiempo de espera: error sending request".into()
            )),
            "Network error: the request timed out: error sending request"
        );
        assert_eq!(
            error_text(&ProviderError::InvalidResponse(
                "el servicio no devolvió JSON válido (línea 1, columna 1)".into()
            )),
            "Invalid response: the service did not return valid JSON (line 1, column 1)"
        );
        assert_eq!(
            error_text(&ProviderError::Api {
                status: 500,
                message: "sin descripción".into()
            }),
            "The service responded with 500: no description"
        );
        // Lo que escribe el sistema o el servicio pasa tal cual.
        assert_eq!(
            error_text(&ProviderError::Network("connection reset".into())),
            "Network error: connection reset"
        );
    });
}

// --- Cobertura del .po -------------------------------------------------------------------------

/// Mensajes fijos de los crates de proveedores. Los crates los escriben en español dentro de
/// `ProviderError::Config`, `InvalidResponse`, `Network`, `System` y en el `message` de `Api`, y la
/// app los traduce con `i18n::provider_detail`: no hay un literal `tr("…")` en el código que los
/// delate, así que se listan aquí. Los que llevan un dato en medio están en
/// `PROVIDER_TEMPLATES`. La prueba `fixed_provider_messages_are_all_listed` compara ambas listas
/// con el código de los proveedores para que no se queden atrás.
const PROVIDER_MESSAGES: &[&str] = &[
    "«Parámetros adicionales» no es un objeto JSON válido",
    "«temperature» debe ser un número",
    "faltan la URL o el modelo",
    "«temperature» debe estar entre 0 y 2",
    "la URL del proxy no es válida (ejemplo: http://127.0.0.1:7890)",
    "«english_variant» debe ser American o British",
    "«portuguese_variant» debe ser Brazilian o European",
    "falta la API key",
    "la API key tiene caracteres que no son válidos",
    "no se pudo crear el cliente HTTP",
    "la URL base debe empezar con http:// o https://",
    "la URL base debe empezar con ws:// o wss://",
    "la voz solo puede tener letras, números y guiones (por ejemplo es-MX-JorgeNeural)",
    "el texto no se puede dividir en bloques para leerlo",
    "no hay texto para leer",
    "no hay voz configurada",
    "la respuesta no es una lista",
    "la respuesta no trae traducción",
    "el modelo no devolvió texto",
    "DeepL no devolvió traducciones",
    "falta la lista de segmentos",
    "la respuesta no trae texto traducido",
    "el servicio terminó sin enviar audio; la voz puede no poder leer este texto",
    "mensaje de texto sin separador de encabezados",
    "mensaje de texto sin encabezado Path",
    "mensaje binario sin largo de encabezados",
    "el largo de encabezados supera el mensaje binario",
    "encabezados binarios que no son UTF-8",
    "mensaje binario que no es de audio",
    "mensaje de audio sin datos",
    "audio con un tipo de contenido inesperado",
    "datos binarios sin tipo de contenido",
    "el audio supera 4 GB",
    "tiempo de espera agotado al conectar",
    "tiempo de espera agotado esperando audio",
    "el servicio cerró la conexión antes de enviar audio",
    "el servicio cerró la conexión antes de terminar el audio",
    "se agotó el tiempo de espera",
    "sin descripción",
    "el servicio rechazó la conexión (¿reloj desfasado?)",
    "PaddleOCR no está instalado: faltan nawisimi-ocr.exe o su carpeta models junto a nawisimi.exe",
    "el procesador no admite AVX2, que PaddleOCR necesita",
    "el motor de PaddleOCR se cerró de forma inesperada",
    "el motor de PaddleOCR no respondió a tiempo",
    "el motor de PaddleOCR es de otra versión",
    "respuesta no válida del motor de PaddleOCR",
    "falta DirectML.dll en Windows (viene con Windows 10 1903 o posterior), y PaddleOCR la necesita",
    "el motor de PaddleOCR no arrancó; se volverá a intentar en unos minutos",
];

/// Una frase de la interfaz: contexto (`msgctxt`) y texto en español.
type Key = (Option<String>, String);

fn lang_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("lang")
}

fn crate_dir(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(name)
}

/// Archivos con la extensión `extension` dentro de `dir`, sin los de pruebas (`tests.rs`).
fn files_in(dir: &Path, extension: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|e| e == extension)
                && path.file_name().is_some_and(|name| name != "tests.rs")
            {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

/// Lee la cadena entre comillas que empieza en `start` (donde hay un `"`). Devuelve su contenido y
/// el índice siguiente. En Rust, una barra al final de la línea une con la siguiente.
fn read_literal(source: &str, start: usize, rust: bool) -> Option<(String, usize)> {
    let mut chars = source[start..].char_indices().peekable();
    if chars.next()?.1 != '"' {
        return None;
    }
    let mut out = String::new();
    while let Some((offset, c)) = chars.next() {
        match c {
            '"' => return Some((out, start + offset + 1)),
            '\\' => match chars.next()?.1 {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                'u' => {
                    // `\u{E735}`
                    chars.next()?;
                    let hex: String = chars
                        .by_ref()
                        .map(|(_, c)| c)
                        .take_while(|c| *c != '}')
                        .collect();
                    out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
                }
                '\n' | '\r' if rust => {
                    // Continuación de línea: se pierden el salto y la sangría de la siguiente.
                    while chars.next_if(|(_, c)| c.is_whitespace()).is_some() {}
                }
                other => out.push(other),
            },
            other => out.push(other),
        }
    }
    None
}

fn skip_whitespace(source: &str, mut index: usize) -> usize {
    while source[index..].starts_with(|c: char| c.is_whitespace()) {
        index += source[index..].chars().next().map_or(1, char::len_utf8);
    }
    index
}

/// Quita del código lo que viene desde su módulo de pruebas.
fn without_tests(source: &str) -> &str {
    let mut from = 0;
    while let Some(found) = source[from..].find("#[cfg(test)]") {
        let at = from + found;
        let after = skip_whitespace(source, at + "#[cfg(test)]".len());
        if source[after..].starts_with("mod ") {
            return &source[..at];
        }
        from = at + 1;
    }
    source
}

/// ¿La línea donde está `index` es un comentario?
fn in_comment_line(source: &str, index: usize) -> bool {
    let line_start = source[..index].rfind('\n').map_or(0, |i| i + 1);
    source[line_start..index].trim_start().starts_with("//")
}

/// Los literales que siguen a cada `call` (por ejemplo `tr(`), sin comentarios. `call` no debe ir
/// pegado a un identificador (`str(`, `sub_tr(`).
fn literals_after(source: &str, call: &str, rust: bool) -> Vec<String> {
    let mut found = Vec::new();
    for (index, _) in source.match_indices(call) {
        let glued = source[..index]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '_');
        if glued || in_comment_line(source, index) {
            continue;
        }
        let mut at = skip_whitespace(source, index + call.len());
        // `Network(format!("…{code}"))`: lo que importa es el texto del `format!`.
        if source[at..].starts_with("format!(") {
            at = skip_whitespace(source, at + "format!(".len());
        }
        if let Some((text, _)) = read_literal(source, at, rust) {
            found.push(text);
        }
    }
    found
}

/// El texto de un `format!` con sus datos como `{}`: `{width}x{height}` pasa a `{}x{}`, y `{{`
/// y `}}` (llaves de verdad) a `{` y `}`.
fn normalize_format(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                out.push('{');
            }
            '{' => {
                for inner in chars.by_ref() {
                    if inner == '}' {
                        break;
                    }
                }
                out.push_str("{}");
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
                out.push('}');
            }
            other => out.push(other),
        }
    }
    out
}

/// Las frases de Rust: `tr("…")` y `tr_args("…", …)`.
fn rust_messages(source: &str) -> Vec<String> {
    let code = without_tests(source);
    let mut found = literals_after(code, "tr(", true);
    found.extend(literals_after(code, "tr_args(", true));
    found
}

/// Una llamada `@tr(...)` de un `.slint`.
#[derive(Debug, PartialEq, Eq)]
struct SlintMessage {
    context: Option<String>,
    id: String,
    plural: Option<String>,
}

fn slint_messages(source: &str) -> Vec<SlintMessage> {
    let mut found = Vec::new();
    for (index, _) in source.match_indices("@tr(") {
        if in_comment_line(source, index) {
            continue;
        }
        let at = skip_whitespace(source, index + "@tr(".len());
        let (first, mut next) = read_literal(source, at, false).expect("@tr sin texto");
        next = skip_whitespace(source, next);
        let (context, id) = if source[next..].starts_with("=>") {
            let at = skip_whitespace(source, next + 2);
            let (id, after) =
                read_literal(source, at, false).expect("@tr sin texto tras el contexto");
            next = skip_whitespace(source, after);
            (Some(first), id)
        } else {
            (None, first)
        };
        let plural = if source[next..].starts_with('|') {
            let at = skip_whitespace(source, next + 1);
            Some(read_literal(source, at, false).expect("@tr sin plural").0)
        } else {
            None
        };
        found.push(SlintMessage {
            context,
            id,
            plural,
        });
    }
    found
}

/// Los marcadores de un texto (`{}`, `{0}`, `{n}`), ordenados: la traducción debe llevar los mismos.
fn placeholders(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find('{') {
        let Some(end) = rest[start..].find('}') else {
            break;
        };
        let name = &rest[start + 1..start + end];
        if name.is_empty() || name == "n" || name.chars().all(|c| c.is_ascii_digit()) {
            found.push(format!("{{{name}}}"));
        }
        rest = &rest[start + 1..];
    }
    found.sort();
    found
}

#[test]
fn the_scanner_reads_what_the_code_writes() {
    assert_eq!(
        rust_messages(
            "let a = tr(\"Uno\");\n// tr(\"Comentario\")\nlet b = i18n::tr_args(\n    \"Dos {}\",\n    &[&x],\n);\nlet c = str(\"No\");\nlet d = tr(&variable);\n"
        ),
        ["Uno", "Dos {}"]
    );
    assert_eq!(
        rust_messages("tr(\"Con \\\"comillas\\\" y\\n salto\")"),
        ["Con \"comillas\" y\n salto"]
    );
    assert_eq!(
        rust_messages("tr(\"Una frase \\\n      partida\");"),
        ["Una frase partida"]
    );
    assert_eq!(
        rust_messages("tr(\"Antes\");\n#[cfg(test)]\nmod tests { fn f() { tr(\"En pruebas\"); } }"),
        ["Antes"]
    );
    assert_eq!(
        rust_messages("#[cfg(test)]\nfn solo_pruebas() {}\ntr(\"Sigue\");\n"),
        ["Sigue"]
    );
    let slint = slint_messages(
        "text: @tr(\"Hola {}\", x);\n// @tr(\"No\")\ntext: @tr(\"Menú\" => \"Abrir\");\ntext: @tr(\"{n} uno\" | \"{n} varios\" % n);\n",
    );
    assert_eq!(
        slint,
        [
            SlintMessage {
                context: None,
                id: "Hola {}".into(),
                plural: None
            },
            SlintMessage {
                context: Some("Menú".into()),
                id: "Abrir".into(),
                plural: None
            },
            SlintMessage {
                context: None,
                id: "{n} uno".into(),
                plural: Some("{n} varios".into())
            },
        ]
    );
    assert_eq!(
        placeholders("{} y {0} y {n} y {source}"),
        ["{0}", "{n}", "{}"]
    );
}

#[test]
fn every_text_of_the_interface_is_translated_and_no_entry_is_left_over() {
    let po = fs::read_to_string(lang_dir().join("en/LC_MESSAGES/nawisimi.po")).unwrap();
    let entries: HashMap<Key, PoEntry> = parse_po(&po)
        .into_iter()
        .filter(|entry| !entry.id.is_empty())
        .map(|entry| ((entry.context.clone(), entry.id.clone()), entry))
        .collect();

    let mut problems = Vec::new();
    let mut used: BTreeSet<Key> = BTreeSet::new();

    // Slint
    let ui_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui");
    for file in files_in(&ui_dir, "slint") {
        let source = fs::read_to_string(&file).unwrap();
        for message in slint_messages(&source) {
            let key = (message.context.clone(), message.id.clone());
            match entries.get(&key) {
                None => problems.push(format!("falta en el .po (Slint): {key:?}")),
                Some(entry) => {
                    let forms = if message.plural.is_some() { 2 } else { 1 };
                    if entry.plural != message.plural {
                        problems.push(format!("el plural no coincide: {key:?}"));
                    }
                    if entry.strings.len() != forms || entry.strings.iter().any(String::is_empty) {
                        problems.push(format!("sin traducir ({forms} formas): {key:?}"));
                    }
                }
            }
            used.insert(key);
        }
    }

    // Rust
    for file in files_in(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), "rs") {
        let source = fs::read_to_string(&file).unwrap();
        for id in rust_messages(&source) {
            let key = (None, id);
            match entries.get(&key) {
                None => problems.push(format!("falta en el .po (Rust): {key:?}")),
                Some(entry) => {
                    if entry.plural.is_some() || entry.strings.first().is_none_or(String::is_empty)
                    {
                        problems.push(format!("sin traducir: {key:?}"));
                    }
                }
            }
            used.insert(key);
        }
    }

    // Mensajes de proveedores
    for message in PROVIDER_MESSAGES.iter().chain(PROVIDER_TEMPLATES) {
        let key = (None, (*message).to_owned());
        match entries.get(&key) {
            None => problems.push(format!("falta en el .po (proveedores): {key:?}")),
            Some(entry) if entry.strings.first().is_none_or(String::is_empty) => {
                problems.push(format!("sin traducir: {key:?}"));
            }
            Some(_) => {}
        }
        used.insert(key);
    }

    // Sobras, dudosas y marcadores que no coinciden
    for (key, entry) in &entries {
        if !used.contains(key) {
            problems.push(format!("sobra en el .po: {key:?}"));
        }
        if entry.fuzzy {
            problems.push(format!("marcada como dudosa (fuzzy): {key:?}"));
        }
        let original = placeholders(&entry.id);
        for (index, translated) in entry.strings.iter().enumerate() {
            let expected = match (&entry.plural, index) {
                (Some(plural), 1..) => placeholders(plural),
                _ => original.clone(),
            };
            if placeholders(translated) != expected {
                problems.push(format!("los marcadores no coinciden: {key:?}"));
            }
        }
    }

    // El escáner no puede quedar ciego sin que nadie lo note: estas frases existen en el código.
    for known in ["Guardar", "{n} carácter", "Guardado.", "hace {} min"] {
        assert!(
            used.contains(&(None, known.to_owned())),
            "el escáner no encontró «{known}»"
        );
    }

    problems.sort();
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}

#[test]
fn fixed_provider_messages_are_all_listed() {
    let sources = [
        crate_dir("nawisimi-providers").join("src"),
        crate_dir("nawisimi-providers-unofficial").join("src"),
        crate_dir("nawisimi-platform-windows").join("src"),
        crate_dir("nawisimi-ocr-paddle").join("src"),
        crate_dir("nawisimi-core").join("src"),
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
    ];
    // Dónde los crates escriben un mensaje en español que puede llegar a la pantalla.
    let calls = [
        "ProviderError::Config(",
        "ProviderError::Network(",
        "ProviderError::InvalidResponse(",
        "ProviderError::System(",
        // El `message` de `ProviderError::Api { status, message }`.
        "message: ",
        "invalid(",
        "unwrap_or(",
        "is_timeout() {",
    ];
    let known = |text: &str| {
        // Un mensaje fijo con un dato opcional al final: «…antes de enviar audio{code}».
        let with_optional_data = text
            .strip_suffix("{}")
            .is_some_and(|fixed| PROVIDER_MESSAGES.contains(&fixed));
        PROVIDER_MESSAGES.contains(&text)
            || PROVIDER_TEMPLATES.contains(&text)
            || with_optional_data
    };
    let mut seen = 0;
    let mut missing = Vec::new();
    for dir in sources {
        for file in files_in(&dir, "rs") {
            let source = fs::read_to_string(&file).unwrap();
            let code = without_tests(&source);
            for call in calls {
                for text in literals_after(code, call, true) {
                    // Solo importan los textos en español: «?» o «» no se traducen.
                    if text.chars().filter(|c| c.is_alphabetic()).count() < 3 {
                        continue;
                    }
                    seen += 1;
                    let text = normalize_format(&text);
                    if !known(&text) {
                        missing.push(format!("{}: {text}", file.display()));
                    }
                }
            }
        }
    }
    assert!(seen > 30, "el escáner casi no encontró mensajes ({seen})");
    assert!(
        missing.is_empty(),
        "mensajes de proveedores sin traducir (agrégalos al .po y a PROVIDER_MESSAGES o PROVIDER_TEMPLATES):\n{}",
        missing.join("\n")
    );
}
