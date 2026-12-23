//! Proveedor de DeepL (API v2, `POST /v2/translate`). Sin streaming: entrega el texto completo de
//! una vez.
//!
//! Documentación: <https://developers.deepl.com/docs/getting-started/auth> (autenticación y
//! endpoints) y <https://developers.deepl.com/docs/getting-started/supported-languages> (idiomas).

use std::fmt;
use std::sync::Arc;

use nawisimi_core::settings_schema::{FieldKind, SettingsField, SettingsSchema, SettingsValues};
use nawisimi_core::{
    DeltaSink, Lang, ProviderDescriptor, ProviderError, TranslateProvider, TranslateRequest,
};
use reqwest::header::{AUTHORIZATION, HeaderValue};
use serde::Deserialize;
use serde_json::json;

use crate::http::{self, REQUEST_TIMEOUT, check_http_url, network_error, redact, safe_excerpt};

/// Las keys de la cuenta gratuita terminan en `:fx` y solo funcionan en este servidor.
const FREE_URL: &str = "https://api-free.deepl.com";
const PRO_URL: &str = "https://api.deepl.com";

/// Además de los campos del esquema, `build` lee la clave `proxy_url` de los valores si está. No
/// forma parte del esquema a propósito: el proxy es uno solo para toda la app (`AppConfig.proxy`),
/// y un campo `Url` del esquema se guardaría en claro en el `config.toml`, con su usuario y clave.
/// La app inyecta `proxy_url` desde `AppConfig.proxy` en los valores antes de llamar a `build`.
pub const DESCRIPTOR: ProviderDescriptor<dyn TranslateProvider> = ProviderDescriptor {
    id: "deepl",
    display_name: "DeepL",
    settings_schema: schema,
    build,
};

fn schema() -> SettingsSchema {
    SettingsSchema {
        fields: vec![
            SettingsField {
                key: "api_key",
                label: "API key",
                kind: FieldKind::Secret,
                required: true,
            },
            // DeepL no acepta `EN` ni `PT` como destino: exige elegir una variante.
            SettingsField {
                key: "english_variant",
                label: "English variant",
                kind: FieldKind::Select {
                    options: EnglishVariant::OPTIONS.map(String::from).to_vec(),
                    default: 0,
                },
                required: false,
            },
            SettingsField {
                key: "portuguese_variant",
                label: "Portuguese variant",
                kind: FieldKind::Select {
                    options: PortugueseVariant::OPTIONS.map(String::from).to_vec(),
                    default: 0,
                },
                required: false,
            },
            // Solo para pruebas o pasarelas propias: el servidor se deduce de la key.
            SettingsField {
                key: "base_url",
                label: "Custom server URL (optional)",
                kind: FieldKind::Url { default: None },
                required: false,
            },
        ],
    }
}

fn build(values: &SettingsValues) -> Result<Arc<dyn TranslateProvider>, ProviderError> {
    let schema = schema();
    let values = SettingsValues::with_defaults(
        &schema,
        values
            .iter()
            .map(|(key, value)| (key.to_owned(), value.clone())),
    );
    crate::ensure_complete(&values, &schema)?;

    let config = DeepLConfig {
        api_key: values.text("api_key").unwrap_or_default().into(),
        base_url: values.text("base_url").map(Into::into),
        proxy_url: values.text("proxy_url").map(Into::into),
        english: values
            .text("english_variant")
            .map_or(Ok(EnglishVariant::default()), EnglishVariant::from_option)?,
        portuguese: values.text("portuguese_variant").map_or(
            Ok(PortugueseVariant::default()),
            PortugueseVariant::from_option,
        )?,
    };
    Ok(Arc::new(DeepL::new(config)?))
}

/// Variante de inglés como destino.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EnglishVariant {
    #[default]
    American,
    British,
}

impl EnglishVariant {
    const OPTIONS: [&'static str; 2] = ["American", "British"];

    fn from_option(text: &str) -> Result<Self, ProviderError> {
        match text {
            "American" => Ok(Self::American),
            "British" => Ok(Self::British),
            _ => Err(ProviderError::Config(
                "«english_variant» debe ser American o British".into(),
            )),
        }
    }

    const fn code(self) -> &'static str {
        match self {
            Self::American => "EN-US",
            Self::British => "EN-GB",
        }
    }
}

/// Variante de portugués como destino.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PortugueseVariant {
    /// Es el valor por defecto: nawisimi se usa sobre todo en español de América.
    #[default]
    Brazilian,
    European,
}

impl PortugueseVariant {
    const OPTIONS: [&'static str; 2] = ["Brazilian", "European"];

    fn from_option(text: &str) -> Result<Self, ProviderError> {
        match text {
            "Brazilian" => Ok(Self::Brazilian),
            "European" => Ok(Self::European),
            _ => Err(ProviderError::Config(
                "«portuguese_variant» debe ser Brazilian o European".into(),
            )),
        }
    }

    const fn code(self) -> &'static str {
        match self {
            Self::Brazilian => "PT-BR",
            Self::European => "PT-PT",
        }
    }
}

#[derive(Clone, Default)]
pub struct DeepLConfig {
    pub api_key: String,
    /// Sin valor, el servidor se deduce de la key (`:fx` es la cuenta gratuita).
    pub base_url: Option<String>,
    /// Viene del proxy global de la app (`AppConfig.proxy`), no del formulario de DeepL.
    pub proxy_url: Option<String>,
    pub english: EnglishVariant,
    pub portuguese: PortugueseVariant,
}

/// A mano para que la API key no aparezca en ningún log ni mensaje de error.
impl fmt::Debug for DeepLConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeepLConfig")
            .field("api_key", &"<redactada>")
            .field(
                "base_url",
                &self.base_url.as_deref().map(|url| redact(url, &[])),
            )
            .field(
                "proxy_url",
                &self.proxy_url.as_deref().map(|url| redact(url, &[])),
            )
            .field("english", &self.english)
            .field("portuguese", &self.portuguese)
            .finish()
    }
}

pub struct DeepL {
    client: reqwest::Client,
    config: DeepLConfig,
    endpoint: String,
    /// `DeepL-Auth-Key <key>`, marcado como sensible para que reqwest no lo muestre en `Debug`.
    authorization: HeaderValue,
}

impl DeepL {
    pub fn new(mut config: DeepLConfig) -> Result<Self, ProviderError> {
        config.api_key = config.api_key.trim().to_owned();
        if config.api_key.is_empty() {
            return Err(ProviderError::Config("falta la API key".into()));
        }
        let base_url = match config.base_url.as_deref().map(str::trim) {
            Some(url) if !url.is_empty() => {
                check_http_url(url, "base_url")?;
                url.trim_end_matches('/').to_owned()
            }
            _ => default_base_url(&config.api_key).to_owned(),
        };
        // Se pasa por la cabecera y no por un parámetro: así no queda en la URL ni en los logs de
        // ningún proxy intermedio.
        let mut authorization =
            HeaderValue::from_str(&format!("DeepL-Auth-Key {}", config.api_key)).map_err(|_| {
                ProviderError::Config("la API key tiene caracteres que no son válidos".into())
            })?;
        authorization.set_sensitive(true);
        Ok(Self {
            client: http::client(config.proxy_url.as_deref())?,
            endpoint: format!("{base_url}/v2/translate"),
            authorization,
            config,
        })
    }

    fn secrets(&self) -> [&str; 1] {
        [self.config.api_key.as_str()]
    }

    /// Código de destino para DeepL. `None` si no admite el idioma.
    fn target_code(&self, lang: Lang) -> Option<&'static str> {
        match lang {
            Lang::English => Some(self.config.english.code()),
            Lang::Portuguese => Some(self.config.portuguese.code()),
            // Como destino exige la escritura; como origen solo existe `ZH`.
            Lang::ChineseSimplified => Some("ZH-HANS"),
            Lang::ChineseTraditional => Some("ZH-HANT"),
            other => source_code(other),
        }
    }

    async fn request_translation(
        &self,
        text: &str,
        source: Option<Lang>,
        target: Lang,
    ) -> Result<Answer, ProviderError> {
        let target_code = self
            .target_code(target)
            .ok_or(ProviderError::UnsupportedLang(target))?;
        let mut body = json!({ "text": [text], "target_lang": target_code });
        if let Some(code) = source.and_then(source_code) {
            body["source_lang"] = json!(code);
        }

        let secrets = self.secrets();
        let response = self
            .client
            .post(&self.endpoint)
            .header(AUTHORIZATION, self.authorization.clone())
            .timeout(REQUEST_TIMEOUT)
            .json(&body)
            .send()
            .await
            .map_err(|error| network_error(error, &secrets))?;

        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(api_error(status.as_u16(), &body, &secrets));
        }
        let bytes = response
            .bytes()
            .await
            .map_err(|error| network_error(error, &secrets))?;
        // El error de serde puede citar un trozo del cuerpo, así que pasa por el redactor.
        let parsed: ApiResponse = serde_json::from_slice(&bytes).map_err(|error| {
            ProviderError::InvalidResponse(safe_excerpt(&error.to_string(), &secrets, 200))
        })?;
        let translation = parsed.translations.into_iter().next().ok_or_else(|| {
            ProviderError::InvalidResponse("DeepL no devolvió traducciones".into())
        })?;
        Ok(Answer {
            text: translation.text,
            detected: translation.detected_source_language,
        })
    }
}

impl fmt::Debug for DeepL {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeepL")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

/// Servidor según la key: `:fx` es la cuenta gratuita.
fn default_base_url(api_key: &str) -> &'static str {
    if api_key.trim().ends_with(":fx") {
        FREE_URL
    } else {
        PRO_URL
    }
}

/// Código de DeepL para un idioma de origen, o `None` si no lo admite.
///
/// Como origen no hay variantes: inglés es `EN`, portugués `PT` y chino `ZH` (simplificado y
/// tradicional se distinguen solo como destino). El `match` es exhaustivo a propósito: al sumar un
/// idioma a `Lang`, el compilador obliga a decidir qué hace DeepL con él.
const fn source_code(lang: Lang) -> Option<&'static str> {
    Some(match lang {
        Lang::Arabic => "AR",
        Lang::ChineseSimplified | Lang::ChineseTraditional => "ZH",
        Lang::Dutch => "NL",
        Lang::English => "EN",
        Lang::French => "FR",
        Lang::German => "DE",
        Lang::Hindi => "HI",
        Lang::Indonesian => "ID",
        Lang::Italian => "IT",
        Lang::Japanese => "JA",
        Lang::Korean => "KO",
        Lang::Polish => "PL",
        Lang::Portuguese => "PT",
        Lang::Russian => "RU",
        Lang::Spanish => "ES",
        Lang::Thai => "TH",
        Lang::Turkish => "TR",
        Lang::Ukrainian => "UK",
        Lang::Vietnamese => "VI",
    })
}

/// Si el idioma que detectó DeepL es el de `lang`. Compara por familia: `ZH` coincide con las dos
/// escrituras del chino, porque DeepL no dice cuál detectó.
fn detected_matches(detected: &str, lang: Lang) -> bool {
    source_code(lang).is_some_and(|code| code.eq_ignore_ascii_case(detected.trim()))
}

struct Answer {
    text: String,
    detected: Option<String>,
}

#[derive(Deserialize)]
struct ApiResponse {
    translations: Vec<Translation>,
}

#[derive(Deserialize)]
struct Translation {
    text: String,
    detected_source_language: Option<String>,
}

#[derive(Deserialize)]
struct ErrorBody {
    message: String,
    detail: Option<String>,
}

/// 403: key inválida o sin permiso. 456: se agotó la cuota de caracteres. 429 y 529: demasiadas
/// peticiones. Para la interfaz las tres últimas son "límite de uso".
fn api_error(status: u16, body: &str, secrets: &[&str]) -> ProviderError {
    match status {
        401 | 403 => ProviderError::Auth,
        429 | 456 | 529 => ProviderError::RateLimited,
        _ => ProviderError::Api {
            status,
            message: safe_excerpt(&error_message(body), secrets, 200),
        },
    }
}

/// El mensaje del cuerpo (`{"message": "...", "detail": "..."}`), o el cuerpo tal cual.
fn error_message(body: &str) -> String {
    match serde_json::from_str::<ErrorBody>(body) {
        Ok(ErrorBody {
            message,
            detail: Some(detail),
        }) => format!("{message} {detail}"),
        Ok(parsed) => parsed.message,
        Err(_) => body.to_owned(),
    }
}

#[async_trait::async_trait]
impl TranslateProvider for DeepL {
    fn id(&self) -> &'static str {
        "deepl"
    }

    fn display_name(&self) -> &str {
        "DeepL"
    }

    /// DeepL admite hoy los 20 idiomas de `Lang`.
    fn supports(&self, lang: Lang) -> bool {
        source_code(lang).is_some()
    }

    async fn translate(
        &self,
        request: &TranslateRequest,
        _deltas: &DeltaSink,
    ) -> Result<String, ProviderError> {
        // Con origen conocido, `effective_target` ya decide entre el destino y el alternativo.
        let answer = self
            .request_translation(&request.text, request.source, request.effective_target())
            .await?;

        // Sin origen, DeepL detecta el idioma y lo informa: si el texto ya estaba en el destino,
        // se pide de nuevo al alternativo. Cuesta una segunda petición, y la primera también se
        // cobra, pero es la única forma de saberlo sin detección local.
        if request.source.is_none()
            && let Some(alternate) = request.alternate.filter(|lang| *lang != request.target)
            && answer
                .detected
                .as_deref()
                .is_some_and(|detected| detected_matches(detected, request.target))
        {
            return self
                .request_translation(&request.text, None, alternate)
                .await
                .map(|retry| retry.text);
        }
        Ok(answer.text)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use nawisimi_core::settings_schema::SettingValue;
    use wiremock::matchers::{body_json, body_partial_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    const KEY: &str = "279a2e9d-83b3-c416-7e2d-f721593e42a0:fx";

    fn provider_with(server: &MockServer, config: DeepLConfig) -> DeepL {
        DeepL::new(DeepLConfig {
            api_key: KEY.into(),
            base_url: Some(server.uri()),
            ..config
        })
        .unwrap()
    }

    fn provider(server: &MockServer) -> DeepL {
        provider_with(server, DeepLConfig::default())
    }

    fn request(source: Option<Lang>, alternate: Option<Lang>) -> TranslateRequest {
        TranslateRequest {
            text: "hola".into(),
            source,
            target: Lang::Spanish,
            alternate,
        }
    }

    fn answer(text: &str, detected: &str) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({
            "translations": [{ "detected_source_language": detected, "text": text }]
        }))
    }

    async fn run(provider: &DeepL, request: &TranslateRequest) -> Result<String, ProviderError> {
        provider.translate(request, &DeltaSink::discard()).await
    }

    #[tokio::test]
    async fn translates_with_the_key_in_the_header_and_the_effective_target() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v2/translate"))
            .and(header(
                "authorization",
                format!("DeepL-Auth-Key {KEY}").as_str(),
            ))
            .and(body_json(json!({
                "text": ["hola"],
                "target_lang": "EN-US",
                "source_lang": "ES",
            })))
            .respond_with(answer("hello", "ES"))
            .expect(1)
            .mount(&server)
            .await;

        // Origen conocido y ya en el destino: traduce al alternativo en una sola petición.
        let result = run(
            &provider(&server),
            &request(Some(Lang::Spanish), Some(Lang::English)),
        )
        .await;
        assert_eq!(result.unwrap(), "hello");

        // La key no viaja en la URL ni en el cuerpo.
        let received = server.received_requests().await.unwrap();
        assert!(!received[0].url.as_str().contains("279a2e9d"));
        assert!(!String::from_utf8_lossy(&received[0].body).contains("279a2e9d"));
    }

    #[tokio::test]
    async fn never_streams() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(answer("hello", "ES"))
            .mount(&server)
            .await;
        let received = std::sync::Arc::new(std::sync::Mutex::new(0));
        let sink = {
            let received = received.clone();
            DeltaSink::new(move |_| *received.lock().unwrap() += 1)
        };
        provider(&server)
            .translate(&request(None, None), &sink)
            .await
            .unwrap();
        assert_eq!(*received.lock().unwrap(), 0);
    }

    #[test]
    fn server_comes_from_the_key() {
        assert_eq!(default_base_url("abc:fx"), "https://api-free.deepl.com");
        assert_eq!(default_base_url(" abc:fx "), "https://api-free.deepl.com");
        assert_eq!(default_base_url("abc"), "https://api.deepl.com");

        let endpoint = |key: &str| {
            DeepL::new(DeepLConfig {
                api_key: key.into(),
                ..Default::default()
            })
            .unwrap()
            .endpoint
        };
        assert_eq!(endpoint("k:fx"), "https://api-free.deepl.com/v2/translate");
        assert_eq!(endpoint("k"), "https://api.deepl.com/v2/translate");
    }

    #[test]
    fn maps_every_lang_to_deepl_codes() {
        let default = DeepL::new(DeepLConfig {
            api_key: KEY.into(),
            ..Default::default()
        })
        .unwrap();
        let british = DeepL::new(DeepLConfig {
            api_key: KEY.into(),
            english: EnglishVariant::British,
            portuguese: PortugueseVariant::European,
            ..Default::default()
        })
        .unwrap();

        // (idioma, origen, destino por defecto)
        let table = [
            (Lang::Arabic, "AR", "AR"),
            (Lang::ChineseSimplified, "ZH", "ZH-HANS"),
            (Lang::ChineseTraditional, "ZH", "ZH-HANT"),
            (Lang::Dutch, "NL", "NL"),
            (Lang::English, "EN", "EN-US"),
            (Lang::French, "FR", "FR"),
            (Lang::German, "DE", "DE"),
            (Lang::Hindi, "HI", "HI"),
            (Lang::Indonesian, "ID", "ID"),
            (Lang::Italian, "IT", "IT"),
            (Lang::Japanese, "JA", "JA"),
            (Lang::Korean, "KO", "KO"),
            (Lang::Polish, "PL", "PL"),
            (Lang::Portuguese, "PT", "PT-BR"),
            (Lang::Russian, "RU", "RU"),
            (Lang::Spanish, "ES", "ES"),
            (Lang::Thai, "TH", "TH"),
            (Lang::Turkish, "TR", "TR"),
            (Lang::Ukrainian, "UK", "UK"),
            (Lang::Vietnamese, "VI", "VI"),
        ];
        assert_eq!(table.len(), Lang::ALL.len());
        for (lang, source, target) in table {
            assert_eq!(source_code(lang), Some(source), "origen de {lang}");
            assert_eq!(default.target_code(lang), Some(target), "destino de {lang}");
            assert!(default.supports(lang), "{lang}");
        }
        assert_eq!(british.target_code(Lang::English), Some("EN-GB"));
        assert_eq!(british.target_code(Lang::Portuguese), Some("PT-PT"));
    }

    #[tokio::test]
    async fn sends_the_chosen_variants_and_the_right_source() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(body_json(json!({
                "text": ["hola"],
                "target_lang": "ZH-HANT",
                "source_lang": "ES",
            })))
            .respond_with(answer("你好", "ES"))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(body_json(json!({
                "text": ["hola"],
                "target_lang": "PT-PT",
                "source_lang": "ES",
            })))
            .respond_with(answer("olá", "ES"))
            .expect(1)
            .mount(&server)
            .await;
        let provider = provider_with(
            &server,
            DeepLConfig {
                portuguese: PortugueseVariant::European,
                ..Default::default()
            },
        );
        let mut request = request(Some(Lang::Spanish), None);
        request.target = Lang::ChineseTraditional;
        assert_eq!(run(&provider, &request).await.unwrap(), "你好");
        request.target = Lang::Portuguese;
        assert_eq!(run(&provider, &request).await.unwrap(), "olá");
    }

    #[tokio::test]
    async fn maps_http_errors() {
        let cases = [
            (403, ProviderError::Auth),
            (456, ProviderError::RateLimited),
            (429, ProviderError::RateLimited),
            (529, ProviderError::RateLimited),
            (
                400,
                ProviderError::Api {
                    status: 400,
                    message: "Value for 'target_lang' not supported.".into(),
                },
            ),
            (
                503,
                ProviderError::Api {
                    status: 503,
                    message: "<html>Service unavailable</html>".into(),
                },
            ),
        ];
        for (status, expected) in cases {
            let server = MockServer::start().await;
            let body = if status == 503 {
                "<html>Service unavailable</html>"
            } else {
                r#"{"message":"Value for 'target_lang' not supported."}"#
            };
            Mock::given(method("POST"))
                .respond_with(ResponseTemplate::new(status).set_body_raw(body, "text/plain"))
                .mount(&server)
                .await;
            let result = run(&provider(&server), &request(None, None)).await;
            assert_eq!(result.unwrap_err(), expected, "estado {status}");
        }
    }

    #[tokio::test]
    async fn empty_or_broken_answers_are_invalid_responses() {
        for body in [r#"{"translations":[]}"#, "no es json"] {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .respond_with(ResponseTemplate::new(200).set_body_raw(body, "application/json"))
                .mount(&server)
                .await;
            let result = run(&provider(&server), &request(None, None)).await;
            assert!(
                matches!(result, Err(ProviderError::InvalidResponse(_))),
                "{body}"
            );
        }
    }

    /// Mockea las dos peticiones del reintento: al destino y al alternativo.
    async fn mount_retry(server: &MockServer, first: ResponseTemplate, second_calls: u64) {
        Mock::given(method("POST"))
            .and(body_partial_json(json!({ "target_lang": "ES" })))
            .respond_with(first)
            .expect(1)
            .mount(server)
            .await;
        Mock::given(method("POST"))
            .and(body_partial_json(json!({ "target_lang": "EN-US" })))
            .respond_with(answer("hello", "ES"))
            .expect(second_calls)
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn retries_with_the_alternate_when_the_text_is_already_in_the_target() {
        let server = MockServer::start().await;
        mount_retry(&server, answer("hola", "ES"), 1).await;
        let result = run(&provider(&server), &request(None, Some(Lang::English))).await;
        assert_eq!(result.unwrap(), "hello");
        // Se verifican las dos peticiones por `expect` al soltar el servidor.
    }

    #[tokio::test]
    async fn does_not_retry_when_the_detected_language_differs() {
        let server = MockServer::start().await;
        mount_retry(&server, answer("hola", "EN"), 0).await;
        let result = run(&provider(&server), &request(None, Some(Lang::English))).await;
        assert_eq!(result.unwrap(), "hola");
    }

    #[tokio::test]
    async fn does_not_retry_without_an_alternate_or_with_a_known_source() {
        // Sin alternativo.
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(answer("hola", "ES"))
            .expect(1)
            .mount(&server)
            .await;
        let result = run(&provider(&server), &request(None, None)).await;
        assert_eq!(result.unwrap(), "hola");

        // Origen conocido distinto del destino: ya se pidió el destino correcto.
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(body_partial_json(
                json!({ "target_lang": "ES", "source_lang": "FR" }),
            ))
            .respond_with(answer("hola", "FR"))
            .expect(1)
            .mount(&server)
            .await;
        let result = run(
            &provider(&server),
            &request(Some(Lang::French), Some(Lang::English)),
        )
        .await;
        assert_eq!(result.unwrap(), "hola");
    }

    #[tokio::test]
    async fn chinese_is_compared_by_family() {
        // DeepL informa `ZH` sin decir la escritura: cuenta como "ya está en el destino".
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(body_partial_json(json!({ "target_lang": "ZH-HANS" })))
            .respond_with(answer("你好", "ZH"))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(body_partial_json(json!({ "target_lang": "EN-US" })))
            .respond_with(answer("hello", "ZH"))
            .expect(1)
            .mount(&server)
            .await;
        let request = TranslateRequest {
            text: "你好".into(),
            source: None,
            target: Lang::ChineseSimplified,
            alternate: Some(Lang::English),
        };
        assert_eq!(run(&provider(&server), &request).await.unwrap(), "hello");
    }

    #[tokio::test]
    async fn the_retry_failing_reports_its_error() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(body_partial_json(json!({ "target_lang": "ES" })))
            .respond_with(answer("hola", "ES"))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(body_partial_json(json!({ "target_lang": "EN-US" })))
            .respond_with(ResponseTemplate::new(456))
            .mount(&server)
            .await;
        let result = run(&provider(&server), &request(None, Some(Lang::English))).await;
        assert_eq!(result.unwrap_err(), ProviderError::RateLimited);
    }

    fn values(pairs: &[(&str, &str)]) -> SettingsValues {
        DESCRIPTOR.values_with_defaults(
            pairs
                .iter()
                .map(|(key, value)| ((*key).to_owned(), SettingValue::Text((*value).into()))),
        )
    }

    #[test]
    fn descriptor_declares_a_required_secret_key() {
        assert_eq!(DESCRIPTOR.id, "deepl");
        let schema = (DESCRIPTOR.settings_schema)();
        let api_key = schema.fields.iter().find(|f| f.key == "api_key").unwrap();
        assert_eq!(api_key.kind, FieldKind::Secret);
        assert!(api_key.required);
        let optional: Vec<&str> = schema
            .fields
            .iter()
            .filter(|f| !f.required)
            .map(|f| f.key)
            .collect();
        assert_eq!(
            optional,
            ["english_variant", "portuguese_variant", "base_url"]
        );
        // El proxy es global: ningún campo del esquema puede guardar una URL de proxy en el TOML.
        assert!(schema.fields.iter().all(|field| field.key != "proxy_url"));
    }

    #[test]
    fn build_fails_without_the_api_key() {
        for empty in [values(&[]), values(&[("api_key", "   ")])] {
            let error = (DESCRIPTOR.build)(&empty).err().unwrap();
            assert!(
                matches!(&error, ProviderError::Config(m) if m.contains("api_key")),
                "{error}"
            );
        }
    }

    #[test]
    fn build_creates_the_provider_and_validates_options() {
        let provider = (DESCRIPTOR.build)(&values(&[("api_key", KEY)])).unwrap();
        assert_eq!(provider.id(), "deepl");
        assert_eq!(provider.display_name(), "DeepL");
        assert!(Lang::ALL.into_iter().all(|lang| provider.supports(lang)));

        let all = values(&[
            ("api_key", KEY),
            ("english_variant", "British"),
            ("portuguese_variant", "European"),
            ("base_url", "http://localhost:3000/"),
            ("proxy_url", "http://127.0.0.1:7890"),
        ]);
        assert!((DESCRIPTOR.build)(&all).is_ok());

        for (field, bad) in [
            ("english_variant", "Australian"),
            ("portuguese_variant", "Angolan"),
            ("base_url", "no es una url"),
            // Aunque no está en el esquema, `build` lee el proxy que inyecta la app.
            ("proxy_url", "::"),
        ] {
            let result = (DESCRIPTOR.build)(&values(&[("api_key", KEY), (field, bad)]));
            assert!(
                matches!(result.err(), Some(ProviderError::Config(_))),
                "{field}"
            );
        }
    }

    #[test]
    fn debug_hides_the_api_key() {
        let provider = DeepL::new(DeepLConfig {
            api_key: KEY.into(),
            base_url: Some("https://usuario:clave-url@gateway.example.com/?key=clave-query".into()),
            proxy_url: Some("http://pepe:clave-proxy@127.0.0.1:7890".into()),
            ..Default::default()
        })
        .unwrap();
        let shown = format!("{provider:?} {:?}", provider.config);
        for leaked in ["279a2e9d", "clave-url", "clave-query", "clave-proxy"] {
            assert!(!shown.contains(leaked), "{leaked} en {shown}");
        }
    }

    #[tokio::test]
    async fn api_key_never_appears_in_errors() {
        // El servicio repite la key en el cuerpo del error, de varias formas.
        let bodies = [
            format!(r#"{{"message":"Invalid request for key {KEY}"}}"#),
            format!(r#"{{"message":"bad","detail":"Authorization: DeepL-Auth-Key {KEY}"}}"#),
            format!("plain text with {KEY} inside"),
            format!("url-encoded {}", KEY.replace(':', "%3A")),
        ];
        for body in bodies {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .respond_with(ResponseTemplate::new(400).set_body_raw(body, "text/plain"))
                .mount(&server)
                .await;
            let error = run(&provider(&server), &request(None, None))
                .await
                .unwrap_err();
            let shown = format!("{error} {error:?}");
            assert!(
                !shown.contains("279a2e9d") && !shown.contains("f721593e42a0"),
                "{shown}"
            );
            assert!(
                matches!(error, ProviderError::Api { status: 400, .. }),
                "{shown}"
            );
        }
    }

    #[tokio::test]
    async fn malformed_success_body_never_leaks_the_key() {
        // El error de serde cita el valor que no esperaba: aquí, la key.
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "translations": KEY })))
            .mount(&server)
            .await;
        let error = run(&provider(&server), &request(None, None))
            .await
            .unwrap_err();
        assert!(
            matches!(error, ProviderError::InvalidResponse(_)),
            "{error:?}"
        );
        let shown = format!("{error} {error:?}");
        assert!(
            !shown.contains("279a2e9d") && !shown.contains("f721593e42a0"),
            "{shown}"
        );
    }

    #[tokio::test]
    async fn api_key_never_appears_in_network_errors() {
        // Puerto cerrado: se reserva un puerto y se suelta antes de conectar.
        let port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        let provider = DeepL::new(DeepLConfig {
            api_key: KEY.into(),
            // Una pasarela mal configurada que lleva la key en la propia URL.
            base_url: Some(format!(
                "http://usuario:{KEY}@127.0.0.1:{port}/?auth_key={KEY}"
            )),
            ..Default::default()
        })
        .unwrap();
        let error = run(&provider, &request(None, None)).await.unwrap_err();
        assert!(matches!(error, ProviderError::Network(_)), "{error:?}");
        let shown = format!("{error} {error:?}");
        assert!(
            !shown.contains("279a2e9d") && !shown.contains("f721593e42a0"),
            "{shown}"
        );
    }

    /// Contra la API real. Cuesta unos pocos caracteres de la cuota. La key se lee de la variable
    /// de entorno `DEEPL_API_KEY` y no se escribe en ningún archivo:
    /// `$env:DEEPL_API_KEY="..."; cargo test -p nawisimi-providers -- --ignored deepl`
    #[tokio::test]
    #[ignore = "llama a la API real de DeepL; requiere DEEPL_API_KEY"]
    async fn real_deepl_translates_and_detects_the_alternate() {
        let api_key = std::env::var("DEEPL_API_KEY").expect("define DEEPL_API_KEY");
        let provider = DeepL::new(DeepLConfig {
            api_key,
            ..Default::default()
        })
        .unwrap();

        let result = run(
            &provider,
            &request(Some(Lang::Spanish), Some(Lang::English)),
        )
        .await
        .unwrap();
        assert!(!result.is_empty() && result != "hola", "{result}");

        // Sin origen: detecta español, ya está en el destino y pasa al inglés.
        let request = TranslateRequest {
            text: "Buenos días, ¿cómo estás?".into(),
            source: None,
            target: Lang::Spanish,
            alternate: Some(Lang::English),
        };
        let result = run(&provider, &request).await.unwrap();
        assert!(result.to_lowercase().contains("morning"), "{result}");
    }
}
