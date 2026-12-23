//! Traducción con el servicio gratuito que usa el traductor integrado de Edge.
//!
//! Protocolo (comprobado en diciembre de 2026): `POST edge.microsoft.com/translate/translatetext
//! ?from=<origen o vacío>&to=<destino>&isEnterpriseClient=false`, con el cuerpo JSON `["texto"]`
//! y sin autenticación. La respuesta es `[{"detectedLanguage":{"language":"en",…},
//! "translations":[{"text":"…","to":"es"}]}]` (`detectedLanguage` falta si se indicó `from`).
//!
//! Importante: el flujo anterior (pedir un JWT a `edge.microsoft.com/translate/auth` y llamar a
//! `api-edge.cognitive.microsofttranslator.com/translate` con `Authorization: Bearer`) ya no
//! existe: `/translate/auth` responde 404 desde mediados de 2026. Por eso este proveedor no
//! guarda ni renueva ningún token. Fuentes que documentan el cambio:
//! https://www.ankio.net/research/technology/microsoft-edge-translate-api,
//! https://github.com/fishjar/kiss-translator (`src/builtin-plugins/microsoft.js`) y
//! https://github.com/mengxi-ream/read-frog (`microsoft.ts`).
//! Es una API interna de Edge: puede cambiar o limitarse sin aviso.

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

pub const ID: &str = "microsoft-edge";
const DISPLAY_NAME: &str = "Microsoft Translator (Edge)";
const DEFAULT_BASE_URL: &str = "https://edge.microsoft.com";
/// El servicio responde igual sin él, pero Edge siempre lo envía y así la petición se parece a
/// la real.
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
                          (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36 Edg/143.0.0.0";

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
            kind: FieldKind::Url { default: None },
            required: false,
        }],
    }
}

fn build(values: &SettingsValues) -> Result<Arc<dyn TranslateProvider>, ProviderError> {
    Ok(Arc::new(MicrosoftEdge::from_settings(
        values.text("base_url"),
        values.text("proxy_url"),
    )?))
}

/// Código de Microsoft Translator. Coincide con la etiqueta de `Lang` (`zh-Hans`, `zh-Hant`,
/// `pt` = portugués de Brasil), pero se deja explícito por si alguno diverge.
fn microsoft_code(lang: Lang) -> &'static str {
    lang.code()
}

#[derive(Debug)]
pub struct MicrosoftEdge {
    client: Client,
    base_url: String,
}

impl MicrosoftEdge {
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
            .post(format!("{}/translate/translatetext", self.base_url))
            .header(reqwest::header::USER_AGENT, USER_AGENT)
            .query(&[
                ("from", source.map_or("", microsoft_code)),
                ("to", microsoft_code(target)),
                ("isEnterpriseClient", "false"),
            ])
            // El cuerpo es un arreglo de textos sueltos, no de objetos `{ "Text": … }`.
            .json(&[text])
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

fn parse_response(value: &Value) -> Result<Translated, ProviderError> {
    let first = value
        .get(0)
        .ok_or_else(|| ProviderError::InvalidResponse("la respuesta no es una lista".into()))?;
    let text = first
        .get("translations")
        .and_then(|translations| translations.get(0))
        .and_then(|translation| translation.get("text"))
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .ok_or_else(|| ProviderError::InvalidResponse("la respuesta no trae traducción".into()))?;
    let detected = first
        .get("detectedLanguage")
        .and_then(|detected| detected.get("language"))
        .and_then(Value::as_str)
        .and_then(Lang::from_code);
    Ok(Translated {
        text: text.to_owned(),
        detected,
    })
}

#[async_trait::async_trait]
impl TranslateProvider for MicrosoftEdge {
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
    use wiremock::matchers::{body_json, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    fn reply(text: &str, detected: Option<&str>) -> serde_json::Value {
        let mut item = json!({ "translations": [{ "text": text, "to": "es" }] });
        if let Some(language) = detected {
            item["detectedLanguage"] = json!({ "language": language, "score": 1.0 });
        }
        json!([item])
    }

    fn request(source: Option<Lang>, target: Lang, alternate: Option<Lang>) -> TranslateRequest {
        TranslateRequest {
            text: "Hello world".into(),
            source,
            target,
            alternate,
        }
    }

    async fn translate(
        server: &MockServer,
        request: &TranslateRequest,
    ) -> Result<String, ProviderError> {
        let provider = MicrosoftEdge::with_base_url(&server.uri()).expect("proveedor");
        provider.translate(request, &DeltaSink::discard()).await
    }

    #[tokio::test]
    async fn translates_with_the_unauthenticated_endpoint() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/translate/translatetext"))
            .and(query_param("from", ""))
            .and(query_param("to", "es"))
            .and(query_param("isEnterpriseClient", "false"))
            .and(body_json(json!(["Hello world"])))
            .respond_with(ResponseTemplate::new(200).set_body_json(reply("Hola mundo", Some("en"))))
            .expect(1)
            .mount(&server)
            .await;
        let result = translate(&server, &request(None, Lang::Spanish, None)).await;
        assert_eq!(result.as_deref(), Ok("Hola mundo"));
    }

    #[tokio::test]
    async fn maps_chinese_scripts_and_a_known_source() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(query_param("from", "zh-Hans"))
            .and(query_param("to", "zh-Hant"))
            .respond_with(ResponseTemplate::new(200).set_body_json(reply("你好", None)))
            .expect(1)
            .mount(&server)
            .await;
        let request = request(
            Some(Lang::ChineseSimplified),
            Lang::ChineseTraditional,
            None,
        );
        assert_eq!(translate(&server, &request).await.as_deref(), Ok("你好"));
    }

    #[tokio::test]
    async fn repeats_to_the_alternate_when_the_text_is_already_in_the_target() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(query_param("to", "es"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(reply("Hello world", Some("es"))),
            )
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(query_param("to", "en"))
            .respond_with(ResponseTemplate::new(200).set_body_json(reply("Hi there", Some("es"))))
            .expect(1)
            .mount(&server)
            .await;
        let request = request(None, Lang::Spanish, Some(Lang::English));
        assert_eq!(
            translate(&server, &request).await.as_deref(),
            Ok("Hi there")
        );
    }

    #[tokio::test]
    async fn goes_straight_to_the_alternate_when_the_source_is_known() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(query_param("from", "es"))
            .and(query_param("to", "en"))
            .respond_with(ResponseTemplate::new(200).set_body_json(reply("Hi", None)))
            .expect(1)
            .mount(&server)
            .await;
        let request = request(Some(Lang::Spanish), Lang::Spanish, Some(Lang::English));
        assert_eq!(translate(&server, &request).await.as_deref(), Ok("Hi"));
    }

    #[tokio::test]
    async fn does_not_repeat_when_the_detected_language_differs() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(reply("Hola", Some("en"))))
            .expect(1)
            .mount(&server)
            .await;
        let request = request(None, Lang::Spanish, Some(Lang::English));
        assert_eq!(translate(&server, &request).await.as_deref(), Ok("Hola"));
    }

    #[tokio::test]
    async fn reports_rate_limit_and_http_errors_without_the_body() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(429))
            .mount(&server)
            .await;
        let result = translate(&server, &request(None, Lang::Spanish, None)).await;
        assert_eq!(result, Err(ProviderError::RateLimited));

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(503).set_body_string("Hello world secreto"))
            .mount(&server)
            .await;
        let error = translate(&server, &request(None, Lang::Spanish, None))
            .await
            .expect_err("debe fallar");
        assert!(
            matches!(error, ProviderError::Api { status: 503, .. }),
            "{error:?}"
        );
        assert!(!error.to_string().contains("secreto"));
    }

    #[tokio::test]
    async fn invalid_responses_are_reported_without_the_content() {
        for body in [
            json!({"error": "otra forma"}),
            json!([]),
            json!([{ "translations": [] }]),
            json!([{ "translations": [{ "text": "" }] }]),
        ] {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .respond_with(ResponseTemplate::new(200).set_body_json(body))
                .mount(&server)
                .await;
            let result = translate(&server, &request(None, Lang::Spanish, None)).await;
            assert!(
                matches!(result, Err(ProviderError::InvalidResponse(_))),
                "{result:?}"
            );
        }
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_string("secreto, no JSON"))
            .mount(&server)
            .await;
        let error = translate(&server, &request(None, Lang::Spanish, None))
            .await
            .expect_err("debe fallar");
        assert!(matches!(error, ProviderError::InvalidResponse(_)));
        assert!(!error.to_string().contains("secreto"));
    }

    #[tokio::test]
    async fn network_errors_do_not_leak_the_url() {
        let provider = MicrosoftEdge::with_base_url("http://127.0.0.1:9").expect("proveedor");
        let error = provider
            .translate(&request(None, Lang::Spanish, None), &DeltaSink::discard())
            .await
            .expect_err("debe fallar");
        assert!(matches!(error, ProviderError::Network(_)), "{error:?}");
        assert!(!error.to_string().contains("127.0.0.1"));
    }

    #[test]
    fn descriptor_builds_and_rejects_invalid_urls() {
        assert!((DESCRIPTOR.build)(&DESCRIPTOR.values_with_defaults([])).is_ok());
        let invalid = DESCRIPTOR.values_with_defaults([(
            "base_url".to_owned(),
            nawisimi_core::settings_schema::SettingValue::Text("ftp://x".into()),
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
            .and(path("/translate/translatetext"))
            .respond_with(ResponseTemplate::new(200).set_body_json(reply("Hola mundo", None)))
            .expect(1)
            .mount(&proxy)
            .await;
        let provider = MicrosoftEdge::from_settings(
            Some("http://edge-que-no-existe.invalid"),
            Some(&proxy.uri()),
        )
        .expect("proveedor");
        let text = provider
            .translate(
                &request(Some(Lang::English), Lang::Spanish, None),
                &DeltaSink::discard(),
            )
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
    #[ignore = "llama al servicio real de Microsoft Edge"]
    async fn real_service_translates() {
        let provider = MicrosoftEdge::new().expect("proveedor");
        let mut req = request(None, Lang::Spanish, Some(Lang::English));
        req.text = "Good morning, how are you today?".into();
        let result = provider
            .translate(&req, &DeltaSink::discard())
            .await
            .expect("traducción");
        println!("en -> es: {result}");
        assert!(result.to_lowercase().contains("buen"));

        req.text = "Buenos días, ¿cómo estás hoy?".into();
        let result = provider
            .translate(&req, &DeltaSink::discard())
            .await
            .expect("traducción");
        println!("es -> en (alternativo): {result}");
        assert!(result.to_lowercase().contains("good morning"));

        req.target = Lang::ChineseTraditional;
        req.alternate = None;
        req.text = "Hello world".into();
        let result = provider
            .translate(&req, &DeltaSink::discard())
            .await
            .expect("traducción");
        println!("en -> zh-Hant: {result}");
        assert!(!result.is_empty());
    }
}
