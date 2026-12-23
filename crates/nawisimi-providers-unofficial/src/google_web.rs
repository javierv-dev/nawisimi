//! Traducción por el endpoint web público de Google Translate, sin API key.
//!
//! Protocolo (comprobado en diciembre de 2026): `POST translate.googleapis.com/translate_a/single`
//! con `client=gtx`, `sl`, `tl`, `dt=t` en la consulta y el texto como `q` en un formulario
//! (POST y no GET para no chocar con el límite del largo de la URL). Es el que usan
//! UlionTse/translators (`GoogleV2`), nidhaloff/deep-translator (`GoogleTranslator`) y
//! translate-shell. La respuesta es un arreglo: `[0]` trae los segmentos `[traducido,
//! original, …]` y `[2]` el idioma de origen detectado.
//! Fuentes: https://github.com/UlionTse/translators y https://github.com/nidhaloff/deep-translator.
//! Es un endpoint sin contrato: Google puede limitarlo (429) o cambiar la forma de la respuesta.

use std::sync::Arc;

use nawisimi_core::settings_schema::{FieldKind, SettingsField, SettingsSchema, SettingsValues};
use nawisimi_core::{
    DeltaSink, Lang, ProviderDescriptor, ProviderError, TranslateProvider, TranslateRequest,
};
use reqwest::Client;
use serde_json::Value;

use crate::http::{
    Translated, base_url, client, network_error, parse_json, status_error, translate_with_alternate,
};

pub const ID: &str = "google-web";
const DISPLAY_NAME: &str = "Google Translate (web)";
const DEFAULT_BASE_URL: &str = "https://translate.googleapis.com";

/// Además de los campos del esquema, `build` lee la clave `proxy_url` de los valores si está. No
/// es un campo del esquema: el proxy es uno solo para toda la app (`AppConfig.proxy`) y la app lo
/// inyecta antes de llamar a `build`.
pub const DESCRIPTOR: ProviderDescriptor<dyn TranslateProvider> = ProviderDescriptor {
    id: ID,
    display_name: DISPLAY_NAME,
    settings_schema,
    build,
};

fn settings_schema() -> SettingsSchema {
    SettingsSchema {
        fields: vec![SettingsField {
            key: "base_url",
            label: "Base URL (for testing)",
            // Sin valor por defecto: si Google mueve el servicio, no queda una URL vieja guardada.
            kind: FieldKind::Url { default: None },
            required: false,
        }],
    }
}

fn build(values: &SettingsValues) -> Result<Arc<dyn TranslateProvider>, ProviderError> {
    Ok(Arc::new(GoogleWeb::from_settings(
        values.text("base_url"),
        values.text("proxy_url"),
    )?))
}

/// Código de Google para cada idioma. Los dos chinos son los únicos que no usan el código de
/// `Lang` tal cual.
fn google_code(lang: Lang) -> &'static str {
    match lang {
        Lang::ChineseSimplified => "zh-CN",
        Lang::ChineseTraditional => "zh-TW",
        other => other.code(),
    }
}

#[derive(Debug)]
pub struct GoogleWeb {
    client: Client,
    base_url: String,
}

impl GoogleWeb {
    pub fn new() -> Result<Self, ProviderError> {
        Self::from_settings(None, None)
    }

    /// Para pruebas: apunta a un servidor simulado.
    pub fn with_base_url(base_url: &str) -> Result<Self, ProviderError> {
        Self::from_settings(Some(base_url), None)
    }

    fn from_settings(custom: Option<&str>, proxy_url: Option<&str>) -> Result<Self, ProviderError> {
        Ok(Self {
            client: client(proxy_url)?,
            base_url: base_url(custom, DEFAULT_BASE_URL)?,
        })
    }

    async fn call(
        &self,
        text: &str,
        source: Option<Lang>,
        target: Lang,
    ) -> Result<Translated, ProviderError> {
        let response = self
            .client
            .post(format!("{}/translate_a/single", self.base_url))
            .query(&[
                ("client", "gtx"),
                ("sl", source.map_or("auto", google_code)),
                ("tl", google_code(target)),
                ("dt", "t"),
                ("ie", "UTF-8"),
                ("oe", "UTF-8"),
            ])
            .form(&[("q", text)])
            .send()
            .await
            .map_err(network_error)?;
        let status = response.status();
        if !status.is_success() {
            return Err(status_error(status));
        }
        let body = response.bytes().await.map_err(network_error)?;
        parse_response(&parse_json(&body)?)
    }
}

/// `[[["traducido","original",…], …], null, "en", …]`: junta los segmentos y lee el idioma.
fn parse_response(value: &Value) -> Result<Translated, ProviderError> {
    let segments = value
        .get(0)
        .and_then(Value::as_array)
        .ok_or_else(|| ProviderError::InvalidResponse("falta la lista de segmentos".into()))?;
    let text: String = segments
        .iter()
        .filter_map(|segment| segment.get(0).and_then(Value::as_str))
        .collect();
    if text.is_empty() {
        return Err(ProviderError::InvalidResponse(
            "la respuesta no trae texto traducido".into(),
        ));
    }
    let detected = value
        .get(2)
        .and_then(Value::as_str)
        .and_then(Lang::from_code);
    Ok(Translated { text, detected })
}

#[async_trait::async_trait]
impl TranslateProvider for GoogleWeb {
    fn id(&self) -> &'static str {
        ID
    }

    fn display_name(&self) -> &str {
        DISPLAY_NAME
    }

    async fn translate(
        &self,
        request: &TranslateRequest,
        _deltas: &DeltaSink,
    ) -> Result<String, ProviderError> {
        if request.text.trim().is_empty() {
            return Ok(request.text.clone());
        }
        translate_with_alternate(request, |target| {
            self.call(&request.text, request.source, target)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use wiremock::matchers::{body_string_contains, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    fn reply(text: &str, detected: &str) -> serde_json::Value {
        json!([
            [[text, "original", null, null, 10]],
            null,
            detected,
            null,
            null,
            null,
            1
        ])
    }

    fn request(source: Option<Lang>, target: Lang, alternate: Option<Lang>) -> TranslateRequest {
        TranslateRequest {
            text: "Hello world".into(),
            source,
            target,
            alternate,
        }
    }

    async fn provider(server: &MockServer) -> GoogleWeb {
        GoogleWeb::with_base_url(&server.uri()).expect("proveedor")
    }

    async fn translate(
        provider: &GoogleWeb,
        request: &TranslateRequest,
    ) -> Result<String, ProviderError> {
        provider.translate(request, &DeltaSink::discard()).await
    }

    #[tokio::test]
    async fn translates_and_joins_the_segments() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/translate_a/single"))
            .and(query_param("client", "gtx"))
            .and(query_param("sl", "auto"))
            .and(query_param("tl", "es"))
            .and(query_param("dt", "t"))
            .and(body_string_contains("q=Hello+world"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                [
                    ["Hola mundo. ", "Hello world. ", null, null, 10],
                    ["¿Qué tal?", "How?", null, null, 10]
                ],
                null,
                "en"
            ])))
            .expect(1)
            .mount(&server)
            .await;
        let result = translate(
            &provider(&server).await,
            &request(None, Lang::Spanish, None),
        )
        .await;
        assert_eq!(result.as_deref(), Ok("Hola mundo. ¿Qué tal?"));
    }

    #[tokio::test]
    async fn maps_languages_to_google_codes() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(query_param("sl", "zh-TW"))
            .and(query_param("tl", "zh-CN"))
            .respond_with(ResponseTemplate::new(200).set_body_json(reply("你好", "zh-TW")))
            .expect(1)
            .mount(&server)
            .await;
        let request = request(
            Some(Lang::ChineseTraditional),
            Lang::ChineseSimplified,
            None,
        );
        let result = translate(&provider(&server).await, &request).await;
        assert_eq!(result.as_deref(), Ok("你好"));
    }

    #[test]
    fn every_language_has_a_google_code() {
        assert_eq!(google_code(Lang::Spanish), "es");
        assert_eq!(google_code(Lang::ChineseSimplified), "zh-CN");
        assert_eq!(google_code(Lang::ChineseTraditional), "zh-TW");
        for lang in Lang::ALL {
            assert!(!google_code(lang).is_empty());
        }
    }

    #[tokio::test]
    async fn repeats_to_the_alternate_when_the_text_is_already_in_the_target() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(query_param("tl", "es"))
            .respond_with(ResponseTemplate::new(200).set_body_json(reply("Hello world", "es")))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(query_param("tl", "en"))
            .respond_with(ResponseTemplate::new(200).set_body_json(reply("Hello world!", "es")))
            .expect(1)
            .mount(&server)
            .await;
        let request = request(None, Lang::Spanish, Some(Lang::English));
        let result = translate(&provider(&server).await, &request).await;
        assert_eq!(result.as_deref(), Ok("Hello world!"));
    }

    #[tokio::test]
    async fn goes_straight_to_the_alternate_when_the_source_is_known() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(query_param("sl", "es"))
            .and(query_param("tl", "en"))
            .respond_with(ResponseTemplate::new(200).set_body_json(reply("Hi", "es")))
            .expect(1)
            .mount(&server)
            .await;
        let request = request(Some(Lang::Spanish), Lang::Spanish, Some(Lang::English));
        let result = translate(&provider(&server).await, &request).await;
        assert_eq!(result.as_deref(), Ok("Hi"));
    }

    #[tokio::test]
    async fn does_not_repeat_when_the_detected_language_differs() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(reply("Hola", "en")))
            .expect(1)
            .mount(&server)
            .await;
        let request = request(None, Lang::Spanish, Some(Lang::English));
        let result = translate(&provider(&server).await, &request).await;
        assert_eq!(result.as_deref(), Ok("Hola"));
    }

    #[tokio::test]
    async fn blank_text_is_not_sent() {
        let server = MockServer::start().await;
        let mut blank = request(None, Lang::Spanish, None);
        blank.text = "  \n".into();
        let result = translate(&provider(&server).await, &blank).await;
        assert_eq!(result.as_deref(), Ok("  \n"));
        assert!(
            server
                .received_requests()
                .await
                .is_some_and(|requests| requests.is_empty())
        );
    }

    #[tokio::test]
    async fn reports_rate_limit() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(429))
            .mount(&server)
            .await;
        let result = translate(
            &provider(&server).await,
            &request(None, Lang::Spanish, None),
        )
        .await;
        assert_eq!(result, Err(ProviderError::RateLimited));
    }

    #[tokio::test]
    async fn other_http_errors_become_api_errors_without_the_body() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(500).set_body_string("Hello world secreto"))
            .mount(&server)
            .await;
        let error = translate(
            &provider(&server).await,
            &request(None, Lang::Spanish, None),
        )
        .await
        .expect_err("debe fallar");
        assert!(
            matches!(error, ProviderError::Api { status: 500, .. }),
            "{error:?}"
        );
        assert!(!error.to_string().contains("secreto"));
    }

    #[tokio::test]
    async fn invalid_responses_are_reported_without_the_content() {
        for body in [
            json!({"error": "otra forma"}),
            json!([[], null, "en"]),
            json!([[[null, "x"]], null, "en"]),
        ] {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .respond_with(ResponseTemplate::new(200).set_body_json(body))
                .mount(&server)
                .await;
            let result = translate(
                &provider(&server).await,
                &request(None, Lang::Spanish, None),
            )
            .await;
            assert!(
                matches!(result, Err(ProviderError::InvalidResponse(_))),
                "{result:?}"
            );
        }
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_string("<html>secreto</html>"))
            .mount(&server)
            .await;
        let error = translate(
            &provider(&server).await,
            &request(None, Lang::Spanish, None),
        )
        .await
        .expect_err("debe fallar");
        assert!(matches!(error, ProviderError::InvalidResponse(_)));
        assert!(!error.to_string().contains("secreto"));
    }

    #[tokio::test]
    async fn network_errors_do_not_leak_the_url() {
        // Puerto cerrado: nadie escucha.
        let provider = GoogleWeb::with_base_url("http://127.0.0.1:9").expect("proveedor");
        let error = translate(&provider, &request(None, Lang::Spanish, None))
            .await
            .expect_err("debe fallar");
        assert!(matches!(error, ProviderError::Network(_)), "{error:?}");
        assert!(!error.to_string().contains("127.0.0.1"));
    }

    #[test]
    fn descriptor_builds_with_and_without_a_base_url() {
        let schema = (DESCRIPTOR.settings_schema)();
        assert_eq!(schema.fields.len(), 1);
        assert!(!schema.fields[0].required);
        assert!((DESCRIPTOR.build)(&DESCRIPTOR.values_with_defaults([])).is_ok());
        let invalid = DESCRIPTOR.values_with_defaults([(
            "base_url".to_owned(),
            nawisimi_core::settings_schema::SettingValue::Text("no es una url".into()),
        )]);
        assert!(matches!(
            (DESCRIPTOR.build)(&invalid),
            Err(ProviderError::Config(_))
        ));
    }

    /// El proxy global llega como `proxy_url` y no es un campo editable del esquema.
    #[tokio::test]
    async fn uses_the_global_proxy_without_exposing_it_in_the_schema() {
        let schema = (DESCRIPTOR.settings_schema)();
        assert!(schema.fields.iter().all(|field| field.key != "proxy_url"));

        // Un servidor simulado hace de proxy: recibe la petición aunque el destino no exista.
        let proxy = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/translate_a/single"))
            .respond_with(ResponseTemplate::new(200).set_body_json(reply("Hola mundo", "en")))
            .expect(1)
            .mount(&proxy)
            .await;
        let provider = GoogleWeb::from_settings(
            Some("http://google-que-no-existe.invalid"),
            Some(&proxy.uri()),
        )
        .expect("proveedor");
        let text = translate(&provider, &request(None, Lang::Spanish, None))
            .await
            .expect("traducción");
        assert_eq!(text, "Hola mundo");

        let mut values = DESCRIPTOR.values_with_defaults([]);
        values.set(
            "proxy_url",
            nawisimi_core::settings_schema::SettingValue::Text("::".into()),
        );
        assert!(matches!(
            (DESCRIPTOR.build)(&values),
            Err(ProviderError::Config(_))
        ));
    }

    /// Contra el servicio real. Se corre a mano: `cargo test -p nawisimi-providers-unofficial -- --ignored`.
    #[tokio::test]
    #[ignore = "llama al servicio real de Google"]
    async fn real_service_translates() {
        let provider = GoogleWeb::new().expect("proveedor");
        let mut req = request(None, Lang::Spanish, Some(Lang::English));
        req.text = "Good morning, how are you today?".into();
        let result = translate(&provider, &req).await.expect("traducción");
        println!("en -> es: {result}");
        assert!(result.to_lowercase().contains("buen"));

        // Texto ya en español: debe pasar al inglés.
        req.text = "Buenos días, ¿cómo estás hoy?".into();
        let result = translate(&provider, &req).await.expect("traducción");
        println!("es -> en (alternativo): {result}");
        assert!(result.to_lowercase().contains("good morning"));

        req.target = Lang::ChineseTraditional;
        req.alternate = None;
        req.text = "Hello".into();
        let result = translate(&provider, &req).await.expect("traducción");
        println!("en -> zh-Hant: {result}");
        assert!(!result.is_empty());
    }
}
