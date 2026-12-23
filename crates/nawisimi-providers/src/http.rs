//! Cliente HTTP compartido por los proveedores y redacción de secretos.
//!
//! Todo texto que venga de la red o de la configuración (errores de reqwest, cuerpos de error del
//! servicio, URLs) pasa por [`redact`] antes de llegar a un `ProviderError`, a un log o a pantalla.

use std::error::Error as _;
use std::time::Duration;

use nawisimi_core::ProviderError;

/// Tiempo máximo para abrir la conexión.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Tiempo máximo sin recibir un solo byte. No es un límite total: una respuesta en streaming puede
/// durar lo que tarde el modelo, mientras siga llegando algo. Es largo porque un modelo de
/// razonamiento puede pensar bastante antes de emitir el primer fragmento.
pub const READ_TIMEOUT: Duration = Duration::from_secs(120);

/// Destinos que nunca pasan por el proxy: un servidor local (Ollama, LM Studio) no es alcanzable
/// desde el proxy, y mandarle ahí lo que se traduce sería además una fuga innecesaria.
const NO_PROXY_HOSTS: &str = "localhost,127.0.0.1,::1";
/// Límite total para las peticiones sin streaming (DeepL). Se aplica por petición, no en el cliente.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Cliente HTTP con tiempos de espera.
///
/// Con `proxy_url`, el tráfico pasa por ese proxy (`http://host:puerto`, con usuario y clave
/// opcionales en la URL), salvo el que va a `localhost`, `127.0.0.1` o `::1`. Sin él, reqwest usa
/// el proxy del sistema (variables `HTTP_PROXY` y `HTTPS_PROXY` o la configuración de Windows). Un
/// texto en blanco cuenta como "sin proxy".
///
/// El proxy es uno solo para toda la app: viene de `AppConfig.proxy` y la app lo entrega a cada
/// proveedor como el valor `proxy_url`, que ya no forma parte de los esquemas.
pub fn client(proxy_url: Option<&str>) -> Result<reqwest::Client, ProviderError> {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(READ_TIMEOUT);
    if let Some(url) = proxy_url.map(str::trim).filter(|url| !url.is_empty()) {
        // El mensaje no repite la URL: puede llevar la clave del proxy.
        let proxy = reqwest::Proxy::all(url)
            .map_err(|_| {
                ProviderError::Config(
                    "la URL del proxy no es válida (ejemplo: http://127.0.0.1:7890)".into(),
                )
            })?
            .no_proxy(reqwest::NoProxy::from_string(NO_PROXY_HOSTS));
        builder = builder.proxy(proxy);
    }
    builder
        .build()
        .map_err(|error| ProviderError::Config(redact(&error.to_string(), &[])))
}

/// Convierte un error de reqwest en `ProviderError::Network`.
///
/// Sin la URL de la petición (puede llevar datos en la consulta) y con toda la cadena de causas,
/// porque el mensaje de arriba solo dice "error sending request" y no ayuda a diagnosticar.
/// `secrets` son los valores exactos que no deben aparecer (la API key); ver [`redact`].
pub(crate) fn network_error(error: reqwest::Error, secrets: &[&str]) -> ProviderError {
    let error = error.without_url();
    let mut message = if error.is_timeout() {
        "se agotó el tiempo de espera".to_owned()
    } else {
        error.to_string()
    };
    let mut cause = error.source();
    while let Some(inner) = cause {
        message.push_str(": ");
        message.push_str(&inner.to_string());
        cause = inner.source();
    }
    ProviderError::Network(redact(&message, secrets))
}

/// Valida que `value` sea una URL http o https. El mensaje no la repite: puede llevar una key.
pub(crate) fn check_http_url(value: &str, field: &str) -> Result<(), ProviderError> {
    match reqwest::Url::parse(value.trim()) {
        Ok(url) if matches!(url.scheme(), "http" | "https") && url.has_host() => Ok(()),
        _ => Err(ProviderError::Config(format!(
            "«{field}» no es una URL http o https válida"
        ))),
    }
}

/// Texto de un cuerpo de error listo para mostrar: sin secretos y recortado a `max_chars`.
/// Se redacta antes de recortar para que un corte no deje a la mitad una key.
pub(crate) fn safe_excerpt(text: &str, secrets: &[&str], max_chars: usize) -> String {
    let redacted = redact(text, secrets);
    let mut excerpt: String = redacted.chars().take(max_chars).collect();
    if redacted.chars().count() > max_chars {
        excerpt.push('…');
    }
    excerpt
}

const MASK: &str = "***";

/// Esquemas de autenticación: lo que sigue es la credencial.
const AUTH_SCHEMES: [&str; 4] = ["bearer", "basic", "token", "deepl-auth-key"];

/// Palabras que nombran una credencial. Un nombre las contiene como último segmento
/// (`client_secret`, `x-auth-token`, `Ocp-Apim-Subscription-Key`).
const SENSITIVE_STEMS: [&str; 7] = [
    "key",
    "token",
    "secret",
    "password",
    "passwd",
    "authorization",
    "cookie",
];

/// Qué tan seguro es que un nombre introduce una credencial.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Strength {
    /// Un nombre compuesto (`api_key`, `x-auth-token`) o un encabezado (`Authorization`): lo que
    /// sigue a `:` o `=` se oculta siempre.
    Strong,
    /// Una palabra suelta (`key`, `token`, `password`) que también aparece en prosa: «Invalid key:
    /// model not found». Tras `:` en texto plano solo se oculta un valor que parezca credencial.
    Weak,
}

fn classify(word: &str) -> Option<Strength> {
    if word == "apikey" {
        return Some(Strength::Strong);
    }
    SENSITIVE_STEMS.iter().find_map(|stem| {
        if word == *stem {
            let is_header = matches!(*stem, "authorization" | "cookie");
            return Some(if is_header {
                Strength::Strong
            } else {
                Strength::Weak
            });
        }
        // El borde `_` o `-` evita que `monkey` cuente como `key`.
        let prefix = word.strip_suffix(stem)?;
        prefix.ends_with(['_', '-']).then_some(Strength::Strong)
    })
}

/// Quita de `text` todo lo que parezca una credencial: los `secrets` exactos (sin distinguir
/// mayúsculas y también con `:` codificado como `%3A`), los valores de encabezados de autenticación
/// (`Authorization`, `Bearer`, `DeepL-Auth-Key`, `Cookie`), parámetros y campos JSON con nombres
/// como `api_key`, `client_secret` o `password`, y el usuario y la clave de una URL
/// (`http://usuario:clave@host`).
///
/// Prefiere ocultar de más, pero no la prosa corriente: tras una palabra suelta como `key`, `token`
/// o `password` seguida de `:`, y tras `Basic`, `Bearer` o `Token`, solo se oculta un valor que
/// parezca una credencial (ver [`looks_like_credential`]). Tras `=` o en JSON se oculta siempre.
pub fn redact(text: &str, secrets: &[&str]) -> String {
    let mut out = text.to_owned();
    for secret in secrets.iter().map(|secret| secret.trim()) {
        if secret.is_empty() {
            continue;
        }
        out = replace_secret(&out, secret);
        if secret.contains(':') {
            out = replace_secret(&out, &secret.replace(':', "%3A"));
            out = replace_secret(&out, &secret.replace(':', "%3a"));
        }
    }
    mask_sensitive(&mask_userinfo(&out))
}

/// Una key más corta que esto, reemplazada en cualquier parte, destruiría palabras corrientes
/// (la key `abc` convertiría «abcdef» en «***def»): se reemplaza solo como palabra completa.
const MIN_SECRET_LEN_FOR_SUBSTRING: usize = 8;

/// Reemplaza `secret` en `text` sin distinguir mayúsculas ASCII.
fn replace_secret(text: &str, secret: &str) -> String {
    // `to_ascii_lowercase` conserva el largo en bytes: los índices valen para el original.
    let lower_text = text.to_ascii_lowercase();
    let lower_secret = secret.to_ascii_lowercase();
    let whole_word_only = secret.chars().count() < MIN_SECRET_LEN_FOR_SUBSTRING;
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut from = 0;
    while let Some(offset) = lower_text[from..].find(&lower_secret) {
        let start = from + offset;
        let end = start + lower_secret.len();
        let is_word_char = |c: char| c.is_alphanumeric() || c == '_';
        let bounded = !text[..start].chars().next_back().is_some_and(is_word_char)
            && !text[end..].chars().next().is_some_and(is_word_char);
        if whole_word_only && !bounded {
            // Sigue buscando justo después del primer carácter de este falso positivo.
            from = start + lower_text[start..].chars().next().map_or(1, char::len_utf8);
            continue;
        }
        out.push_str(&text[copied..start]);
        out.push_str(MASK);
        copied = end;
        from = end;
    }
    out.push_str(&text[copied..]);
    out
}

/// Recorre `text` por «palabras» (letras, dígitos, `_` y `-`) y oculta el valor que sigue a las que
/// nombran una credencial o son un esquema de autenticación. Trabaja sobre una copia en minúsculas
/// ASCII (mismos índices que el original). Todas las posiciones de corte son ASCII, así que nunca
/// caen en medio de un carácter de varios bytes.
fn mask_sensitive(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut at = 0;
    while at < bytes.len() {
        if !is_name_byte(bytes[at]) {
            at += 1;
            continue;
        }
        // Se salta la palabra entera: `monkey` es una palabra y no empieza con `key`.
        let word_end = at + bytes[at..].iter().take_while(|&&b| is_name_byte(b)).count();
        let word = &lower[at..word_end];
        if let Some((start, end)) = value_to_mask(text, bytes, word, word_end) {
            out.push_str(&text[copied..start]);
            out.push_str(MASK);
            copied = end;
            at = end;
        } else {
            at = word_end;
        }
    }
    out.push_str(&text[copied..]);
    out
}

fn is_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
}

fn is_quote(byte: u8) -> bool {
    matches!(byte, b'"' | b'\'')
}

/// Largo de una comilla en `pos`, escapada o no (`"` o `\"`); 0 si no hay.
fn quote_len(bytes: &[u8], pos: usize) -> usize {
    match (bytes.get(pos), bytes.get(pos + 1)) {
        (Some(b'\\'), Some(&next)) if is_quote(next) => 2,
        (Some(&byte), _) if is_quote(byte) => 1,
        _ => 0,
    }
}

fn skip_whitespace(bytes: &[u8], mut pos: usize) -> usize {
    while bytes.get(pos).is_some_and(u8::is_ascii_whitespace) {
        pos += 1;
    }
    pos
}

/// Rango `(inicio, fin)` del valor que hay que ocultar tras la palabra `word`, que termina en
/// `word_end`, o `None` si no hay nada que ocultar.
fn value_to_mask(text: &str, bytes: &[u8], word: &str, word_end: usize) -> Option<(usize, usize)> {
    if let Some(strength) = classify(word)
        && let Some(found) = named_value(text, bytes, word, word_end, strength)
    {
        return Some(found);
    }
    scheme_value(text, bytes, word, word_end)
}

/// Valor de `nombre = valor`, `nombre: valor` o `"nombre" : "valor"` (también con comillas
/// escapadas, como en un JSON dentro de otro texto, y con espacios, tabuladores o saltos de línea
/// alrededor del separador).
fn named_value(
    text: &str,
    bytes: &[u8],
    word: &str,
    word_end: usize,
    strength: Strength,
) -> Option<(usize, usize)> {
    // Cierre de comilla del nombre en JSON: "api_key":
    let closing = quote_len(bytes, word_end);
    let is_json = closing > 0;
    let separator_at = skip_whitespace(bytes, word_end + closing);
    let separator = *bytes.get(separator_at)?;
    if !matches!(separator, b'=' | b':') {
        return None;
    }
    let mut start = skip_whitespace(bytes, separator_at + 1);
    start += quote_len(bytes, start);

    let always = separator == b'=' || is_json || strength == Strength::Strong;
    if always {
        // `Authorization: Bearer abc`: el valor es el esquema y también lo que sigue.
        start = skip_scheme(bytes, start);
    }
    let is_cookie = word.ends_with("cookie");
    let end = value_end(bytes, start, is_cookie);
    if end <= start || !(always || looks_like_credential(&text[start..end])) {
        return None;
    }
    Some((start, end))
}

/// `Bearer abc123`, `Basic abc123`, `Token abc123` y `DeepL-Auth-Key abc123` sin un nombre antes.
fn scheme_value(text: &str, bytes: &[u8], word: &str, word_end: usize) -> Option<(usize, usize)> {
    if !AUTH_SCHEMES.contains(&word) || !bytes.get(word_end).is_some_and(u8::is_ascii_whitespace) {
        return None;
    }
    // Se salta todo el espacio en blanco: un doble espacio, un tabulador o un salto de línea no
    // deben dejar pasar la credencial.
    let start = skip_whitespace(bytes, word_end);
    let end = value_end(bytes, start, false);
    if end <= start {
        return None;
    }
    // `DeepL-Auth-Key` solo existe como encabezado; las otras tres palabras son del idioma corriente
    // («This is a basic example»).
    (word == "deepl-auth-key" || looks_like_credential(&text[start..end])).then_some((start, end))
}

/// Si en `pos` hay un esquema de autenticación seguido de espacio y de otro valor, devuelve dónde
/// empieza ese valor. Si no, `pos`.
fn skip_scheme(bytes: &[u8], pos: usize) -> usize {
    let len = bytes[pos.min(bytes.len())..]
        .iter()
        .take_while(|&&b| is_name_byte(b))
        .count();
    let word_end = pos + len;
    let is_scheme =
        std::str::from_utf8(&bytes[pos..word_end]).is_ok_and(|word| AUTH_SCHEMES.contains(&word));
    if is_scheme && bytes.get(word_end).is_some_and(u8::is_ascii_whitespace) {
        let after = skip_whitespace(bytes, word_end);
        if after < bytes.len() && !is_value_end(bytes, after, false) {
            return after;
        }
    }
    pos
}

/// Hasta dónde llega el valor que empieza en `start`. Con `until_line_end` (una `Cookie`, cuyo
/// valor lleva espacios y `;`) solo lo cortan el fin de línea y las comillas.
fn value_end(bytes: &[u8], start: usize, until_line_end: bool) -> usize {
    (start..bytes.len())
        .find(|&pos| is_value_end(bytes, pos, until_line_end))
        .unwrap_or(bytes.len())
}

fn is_value_end(bytes: &[u8], pos: usize, until_line_end: bool) -> bool {
    let byte = bytes[pos];
    // Una comilla escapada (`\"`) cierra el valor de un JSON dentro de otro texto; una barra suelta
    // es parte del valor.
    if is_quote(byte) || (byte == b'\\' && quote_len(bytes, pos) > 0) {
        return true;
    }
    if until_line_end {
        // También el `\n` y `\r` escritos como texto, de un encabezado dentro de un JSON.
        return matches!(byte, b'\r' | b'\n')
            || (byte == b'\\' && matches!(bytes.get(pos + 1), Some(b'n' | b'r')));
    }
    byte.is_ascii_whitespace()
        || matches!(byte, b'&' | b',' | b';' | b'}' | b']' | b')' | b'<' | b'>')
}

/// ¿Parece una credencial y no una palabra? Pide al menos 8 caracteres seguidos de `[A-Za-z0-9._~+/=-]`
/// que no sean solo letras de una palabra común (minúsculas, o con la primera en mayúscula): «example»
/// y «Authentication» no pasan; `sk-live-0123456789`, `YWJjOjEyMw==` y `Abc12345` sí. Un texto de
/// 24 o más letras minúsculas seguidas pasa (una passphrase), porque ninguna palabra es tan larga.
fn looks_like_credential(value: &str) -> bool {
    let run = value
        .bytes()
        .take_while(|&b| b.is_ascii_alphanumeric() || b"._~+/=-".contains(&b))
        .count();
    let run = &value.as_bytes()[..run];
    if run.len() < 8 {
        return false;
    }
    let is_plain_word =
        run.iter().enumerate().all(|(i, &b)| {
            b == b'-' || b.is_ascii_lowercase() || (i == 0 && b.is_ascii_uppercase())
        }) && run.iter().any(u8::is_ascii_alphabetic);
    !is_plain_word || run.len() >= 24
}

/// Reemplaza `usuario:clave@` por `***@` en toda URL con esquema (`http://usuario:clave@host`).
fn mask_userinfo(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find("://") {
        let (head, tail) = rest.split_at(pos + 3);
        out.push_str(head);
        let authority_end = tail
            .find(|c: char| {
                c.is_whitespace() || matches!(c, '/' | '?' | '#' | '"' | '\'' | '<' | '>')
            })
            .unwrap_or(tail.len());
        match tail[..authority_end].rfind('@') {
            Some(at) => {
                out.push_str(MASK);
                out.push('@');
                rest = &tail[at + 1..];
            }
            None => rest = tail,
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    #[test]
    fn redacts_exact_secrets_even_when_url_encoded() {
        let key = "279a2e9d-83b3:fx";
        let text = format!("fallo con {key} y con 279a2e9d-83b3%3Afx y con 279a2e9d-83b3%3afx");
        let shown = redact(&text, &[key]);
        assert!(!shown.contains("279a2e9d"), "{shown}");
        assert_eq!(shown, "fallo con *** y con *** y con ***");
    }

    #[test]
    fn redacts_authentication_headers() {
        let cases = [
            "Authorization: DeepL-Auth-Key abc123:fx",
            "authorization: Bearer sk-abc123",
            "Authorization: Basic YWJjOjEyMw==",
            "x-api-key: sk-abc123",
            "Proxy-Authorization: Basic YWJj",
            "{\"authorization\":\"Bearer sk-abc123\"}",
        ];
        for case in cases {
            let shown = redact(case, &[]);
            for leaked in ["abc123", "YWJj"] {
                assert!(!shown.contains(leaked), "{case} -> {shown}");
            }
        }
    }

    #[test]
    fn redacts_named_values_in_queries_and_json() {
        assert_eq!(
            redact("GET /v1?api-key=abc&model=m", &[]),
            "GET /v1?api-key=***&model=m"
        );
        assert_eq!(
            redact(r#"{"api_key":"abc","model":"m"}"#, &[]),
            r#"{"api_key":"***","model":"m"}"#
        );
        assert_eq!(redact("token=abc,next", &[]), "token=***,next");
        // Tras `:` en texto plano, una palabra suelta solo oculta lo que parece una credencial.
        assert_eq!(redact("Token: abc12345XYZ", &[]), "Token: ***");
    }

    /// Cada caso es `(texto, lo que no debe quedar)`.
    #[test]
    fn redacts_values_whatever_the_spacing_and_escaping() {
        let cases = [
            (r#"{"api_key" : "abc123"}"#, "abc123"),
            ("api_key = abc123", "abc123"),
            ("api_key\t=\tabc123", "abc123"),
            ("\"api_key\"\n:\n\"abc\"", "abc"),
            (r#"{\"api_key\":\"abc123\"}"#, "abc123"),
            (r#"{\"api_key\" : \"abc123\", \"model\": \"m\"}"#, "abc123"),
            ("Authorization: Bearer  abc123", "abc123"),
            ("Authorization: Bearer\tabc123", "abc123"),
            ("Authorization: Bearer\nabc123", "abc123"),
            ("Authorization:\r\n Bearer \r\n abc123", "abc123"),
            ("client_secret=abc123", "abc123"),
            ("refresh_token=abc123", "abc123"),
            ("private_key: abc123", "abc123"),
            ("access-token=abc123", "abc123"),
            ("x-auth-token: abc123", "abc123"),
            ("Ocp-Apim-Subscription-Key: abc123", "abc123"),
            ("X-DeepL-Auth-Key: abc123", "abc123"),
            ("--api-key=abc123", "abc123"),
            ("Cookie: session=abc123; theme=dark", "abc123"),
            ("Cookie: session=abc123; theme=dark", "dark"),
            ("Set-Cookie: sid=abc123; Path=/; HttpOnly", "abc123"),
            ("DeepL-Auth-Key abc123:fx", "abc123"),
            ("Authorization: DeepL-Auth-Key abc123:fx", "abc123"),
            ("password=abc123", "abc123"),
            ("password: Xk9mZ2pQ7w", "Xk9mZ2pQ7w"),
            ("Bearer sk-live-0123456789abcdef", "0123456789"),
            ("Basic YWJjOjEyMw==", "YWJjOjEyMw"),
        ];
        for (text, leaked) in cases {
            let shown = redact(text, &[]);
            assert!(!shown.contains(leaked), "{text:?} -> {shown:?}");
            assert!(shown.contains(MASK), "{text:?} -> {shown:?}");
        }
    }

    #[test]
    fn keeps_the_structure_around_the_masked_value() {
        assert_eq!(
            redact(r#"{"api_key" : "abc123", "model": "m"}"#, &[]),
            r#"{"api_key" : "***", "model": "m"}"#
        );
        assert_eq!(
            redact(r#"{\"api_key\":\"abc123\",\"x\":1}"#, &[]),
            r#"{\"api_key\":\"***\",\"x\":1}"#
        );
        assert_eq!(
            redact("Authorization: Bearer  abc123\nHost: x", &[]),
            "Authorization: Bearer  ***\nHost: x"
        );
        assert_eq!(
            redact("Cookie: a=b; c=d\nHost: x", &[]),
            "Cookie: ***\nHost: x"
        );
        assert_eq!(redact("key=abc&model=m", &[]), "key=***&model=m");
    }

    #[test]
    fn does_not_mask_ordinary_prose() {
        for text in [
            "This is a basic example",
            "Basic auth is not supported",
            "Basic Authentication failed",
            "Invalid key: model not found",
            "Unexpected token: foo",
            "password: must be 8 chars",
            "Invalid token: expired",
            "the secret: unknown",
            "Bearer token expected",
            "invalid_grant: token expired",
        ] {
            assert_eq!(redact(text, &[]), text);
        }
    }

    #[test]
    fn compound_names_need_a_word_boundary_on_the_left() {
        // `monkey` no es `key`, pero `private_key` y `x-api-key` sí terminan en uno.
        for text in ["monkey=1", "turkey: roast", "keyboard=azerty", "secrets=2"] {
            assert_eq!(redact(text, &[]), text);
        }
        assert_eq!(redact("my_key=1", &[]), "my_key=***");
    }

    #[test]
    fn exact_secrets_ignore_ascii_case() {
        let key = "Sk-Live-0123456789AbCdEf";
        let text = format!(
            "a {} b {} c",
            key.to_ascii_uppercase(),
            key.to_ascii_lowercase()
        );
        assert_eq!(redact(&text, &[key]), "a *** b *** c");
    }

    #[test]
    fn short_secrets_are_replaced_only_as_whole_words() {
        // Una key de 3 letras no debe destruir las palabras que la contienen.
        assert_eq!(
            redact("abcdef abc xabc ABC abc_1 (abc)", &["abc"]),
            "abcdef *** xabc *** abc_1 (***)"
        );
        // Con 8 o más caracteres se reemplaza en cualquier parte.
        assert_eq!(redact("xabcdefghx", &["abcdefgh"]), "x***x");
        // Los bordes de un texto con letras de varios bytes cuentan como límite de palabra.
        assert_eq!(redact("ñabc abc", &["abc"]), "ñabc ***");
    }

    #[test]
    fn redacts_url_credentials() {
        let shown = redact("error con http://usuario:clave@proxy:8080/ruta", &[]);
        assert_eq!(shown, "error con http://***@proxy:8080/ruta");
        assert!(!shown.contains("clave"));
    }

    #[test]
    fn leaves_harmless_text_alone() {
        for text in [
            "model not found",
            "monkey=banana turkey: roast",
            "la clave de acceso es ñandú",
            "https://api.example.com/v1/chat/completions",
            "keys=2 tokens used",
            "max_tokens=512 y temperature=0.3",
        ] {
            assert_eq!(redact(text, &[]), text);
        }
    }

    #[test]
    fn multibyte_text_around_a_secret_stays_intact() {
        assert_eq!(redact("ñandú key=abc ñ", &[]), "ñandú key=*** ñ");
        assert_eq!(redact("日本語 secret", &["secret"]), "日本語 ***");
    }

    #[test]
    fn excerpt_redacts_before_cutting() {
        let text = format!("{}key=sk-very-long-secret-value", "x ".repeat(5));
        let shown = safe_excerpt(&text, &[], 14);
        assert!(!shown.contains("secret"), "{shown}");
        assert!(shown.ends_with('…'));
    }

    #[test]
    fn http_urls_are_validated_without_echoing_them() {
        assert!(check_http_url("https://api.example.com/v1", "base_url").is_ok());
        assert!(check_http_url("http://localhost:11434/v1", "base_url").is_ok());
        for bad in ["", "api.example.com", "ftp://x/?key=secreto", "http://"] {
            let error = check_http_url(bad, "base_url").unwrap_err().to_string();
            assert!(
                !error.contains("secreto") && error.contains("base_url"),
                "{error}"
            );
        }
    }

    #[test]
    fn invalid_proxy_url_does_not_leak_it() {
        let error = client(Some("::clave-secreta::")).unwrap_err().to_string();
        assert!(!error.contains("clave-secreta"), "{error}");
    }

    #[test]
    fn blank_proxy_means_no_proxy() {
        assert!(client(None).is_ok());
        assert!(client(Some("   ")).is_ok());
    }

    #[test]
    fn socks5_proxy_builds_a_client() {
        // Sin la feature `socks` de reqwest, esto falla al construir.
        assert!(client(Some("socks5://127.0.0.1:1080")).is_ok());
        assert!(client(Some("socks5h://127.0.0.1:1080")).is_ok());
    }

    /// Un servidor local (Ollama, LM Studio) no es alcanzable desde el proxy: no debe pasar por él.
    #[tokio::test]
    async fn loopback_requests_skip_the_proxy() {
        let proxy = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_string("por el proxy"))
            .expect(0)
            .mount(&proxy)
            .await;
        let local = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/hola"))
            .respond_with(ResponseTemplate::new(200).set_body_string("directo"))
            .expect(1)
            .mount(&local)
            .await;

        let client = client(Some(&proxy.uri())).unwrap();
        let body = client
            .get(format!("{}/hola", local.uri()))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert_eq!(body, "directo");
        assert!(proxy.received_requests().await.unwrap().is_empty());
    }

    /// Un servidor HTTP simple hace de proxy: recibe la petición en forma absoluta
    /// (`GET http://host/ruta`) aunque el destino no exista.
    #[tokio::test]
    async fn requests_go_through_the_given_proxy() {
        let proxy = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/hola"))
            .respond_with(ResponseTemplate::new(200).set_body_string("por el proxy"))
            .expect(1)
            .mount(&proxy)
            .await;

        let client = client(Some(&proxy.uri())).unwrap();
        let body = client
            .get("http://destino-que-no-existe.invalid/hola")
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert_eq!(body, "por el proxy");
    }
}
