//! Proveedor para cualquier API compatible con `/chat/completions` de OpenAI: OpenAI, Groq,
//! OpenRouter, DeepSeek, Ollama, LM Studio… La respuesta llega en streaming (SSE).

use std::fmt;

use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::json;
use tikray_core::{DeltaSink, ProviderError, TranslateProvider, TranslateRequest};

use crate::http::{self, network_error};
use crate::sse::{self, LineBuffer};

#[derive(Clone)]
pub struct OpenAiCompatConfig {
    /// Hasta la versión, sin `/chat/completions`: `https://api.openai.com/v1`.
    pub base_url: String,
    pub model: String,
    /// Opcional: los servidores locales (Ollama, LM Studio) no la piden.
    pub api_key: Option<String>,
}

/// A mano para que la API key no aparezca en ningún log ni mensaje de error.
impl fmt::Debug for OpenAiCompatConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenAiCompatConfig")
            // Sin la consulta: algunas pasarelas llevan la key ahí (`?api-key=`).
            .field(
                "base_url",
                &self.base_url.split('?').next().unwrap_or_default(),
            )
            .field("model", &self.model)
            .field("api_key", &self.api_key.as_ref().map(|_| "<redactada>"))
            .finish()
    }
}

pub struct OpenAiCompat {
    client: reqwest::Client,
    config: OpenAiCompatConfig,
    display_name: String,
}

impl OpenAiCompat {
    pub fn new(config: OpenAiCompatConfig) -> Result<Self, ProviderError> {
        if config.base_url.trim().is_empty() || config.model.trim().is_empty() {
            return Err(ProviderError::Config("faltan la URL o el modelo".into()));
        }
        Ok(Self {
            client: http::client()?,
            display_name: config.model.clone(),
            config,
        })
    }

    fn endpoint(&self) -> String {
        format!(
            "{}/chat/completions",
            self.config.base_url.trim().trim_end_matches('/')
        )
    }
}

impl fmt::Debug for OpenAiCompat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenAiCompat")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

/// Instrucciones del modelo. En inglés porque los modelos las siguen mejor que en otros idiomas.
fn system_prompt(request: &TranslateRequest) -> String {
    let target = request.target.english_name();
    let mut prompt =
        format!("You are a translation engine. Translate the user's text into {target}.");
    if let Some(alternate) = request.alternate {
        let alternate = alternate.english_name();
        prompt.push_str(&format!(
            " If the text is already in {target}, translate it into {alternate} instead."
        ));
    }
    // El idioma detectado solo orienta: el modelo puede corregir una detección dudosa.
    if let Some(source) = request.source {
        let source = source.english_name();
        prompt.push_str(&format!(" The text is most likely in {source}."));
    }
    prompt.push_str(
        " Reply with the translation only, without quotes, notes or explanations, \
         and keep the original line breaks.",
    );
    prompt
}

#[derive(Deserialize)]
struct Chunk {
    #[serde(default)]
    choices: Vec<Choice>,
    error: Option<ApiError>,
}

#[derive(Deserialize)]
struct Choice {
    delta: Delta,
}

#[derive(Deserialize)]
struct Delta {
    content: Option<String>,
}

#[derive(Deserialize)]
struct ErrorBody {
    error: ApiError,
}

#[derive(Deserialize)]
struct ApiError {
    message: String,
}

#[async_trait::async_trait]
impl TranslateProvider for OpenAiCompat {
    fn id(&self) -> &'static str {
        "openai-compat"
    }

    fn display_name(&self) -> &str {
        &self.display_name
    }

    async fn translate(
        &self,
        request: &TranslateRequest,
        deltas: &DeltaSink,
    ) -> Result<String, ProviderError> {
        let body = json!({
            "model": self.config.model,
            "stream": true,
            "messages": [
                { "role": "system", "content": system_prompt(request) },
                { "role": "user", "content": request.text },
            ],
        });
        let mut builder = self.client.post(self.endpoint()).json(&body);
        if let Some(key) = &self.config.api_key {
            builder = builder.bearer_auth(key);
        }
        let response = builder.send().await.map_err(network_error)?;

        let status = response.status();
        if !status.is_success() {
            return Err(match status.as_u16() {
                401 | 403 => ProviderError::Auth,
                429 => ProviderError::RateLimited,
                code => {
                    let text = response.text().await.unwrap_or_default();
                    ProviderError::Api {
                        status: code,
                        message: error_message(&text),
                    }
                }
            });
        }

        let mut text = String::new();
        let mut lines = LineBuffer::default();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(network_error)?;
            for line in lines.push(&chunk) {
                let Some(data) = sse::data(&line) else {
                    continue;
                };
                if data == "[DONE]" {
                    return finish(text);
                }
                let chunk: Chunk = serde_json::from_str(data)
                    .map_err(|error| ProviderError::InvalidResponse(error.to_string()))?;
                if let Some(error) = chunk.error {
                    return Err(ProviderError::Api {
                        status: status.as_u16(),
                        message: error.message,
                    });
                }
                if let Some(content) = chunk
                    .choices
                    .into_iter()
                    .next()
                    .and_then(|choice| choice.delta.content)
                    .filter(|content| !content.is_empty())
                {
                    text.push_str(&content);
                    deltas.send(content);
                }
            }
        }
        // Algunos servidores cierran sin enviar [DONE].
        finish(text)
    }
}

fn finish(text: String) -> Result<String, ProviderError> {
    if text.trim().is_empty() {
        return Err(ProviderError::InvalidResponse(
            "el modelo no devolvió texto".into(),
        ));
    }
    Ok(text)
}

/// El mensaje del cuerpo de error (`{"error": {"message": ...}}`), o el cuerpo recortado.
fn error_message(body: &str) -> String {
    match serde_json::from_str::<ErrorBody>(body) {
        Ok(parsed) => parsed.error.message,
        Err(_) => body.chars().take(200).collect(),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::{Arc, Mutex};

    use wiremock::matchers::{body_partial_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use tikray_core::Lang;

    fn request() -> TranslateRequest {
        TranslateRequest {
            text: "hola".into(),
            source: None,
            target: Lang::Spanish,
            alternate: Some(Lang::English),
        }
    }

    fn provider(server: &MockServer, api_key: Option<&str>) -> OpenAiCompat {
        OpenAiCompat::new(OpenAiCompatConfig {
            base_url: format!("{}/v1/", server.uri()),
            model: "test-model".into(),
            api_key: api_key.map(Into::into),
        })
        .unwrap()
    }

    fn sse_body(parts: &[&str]) -> String {
        let mut body = String::from(": keep-alive\n\n");
        for part in parts {
            let chunk = json!({ "choices": [{ "delta": { "content": part } }] });
            body.push_str(&format!("data: {chunk}\n\n"));
        }
        body.push_str("data: [DONE]\n\n");
        body
    }

    /// Traduce y devuelve el resultado y los fragmentos recibidos.
    async fn run(provider: &OpenAiCompat) -> (Result<String, ProviderError>, Vec<String>) {
        let received = Arc::new(Mutex::new(Vec::new()));
        let sink = {
            let received = received.clone();
            DeltaSink::new(move |delta| received.lock().unwrap().push(delta))
        };
        let result = provider.translate(&request(), &sink).await;
        let deltas = received.lock().unwrap().clone();
        (result, deltas)
    }

    #[tokio::test]
    async fn streams_the_translation() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .and(header("authorization", "Bearer test-key"))
            .and(body_partial_json(
                json!({ "model": "test-model", "stream": true }),
            ))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_raw(sse_body(&["Hel", "", "lo ñ"]), "text/event-stream"),
            )
            .expect(1)
            .mount(&server)
            .await;

        let (result, deltas) = run(&provider(&server, Some("test-key"))).await;
        assert_eq!(result.unwrap(), "Hello ñ");
        assert_eq!(deltas, ["Hel", "lo ñ"]);
    }

    #[tokio::test]
    async fn maps_http_errors() {
        let cases = [
            (401, ProviderError::Auth),
            (429, ProviderError::RateLimited),
            (
                400,
                ProviderError::Api {
                    status: 400,
                    message: "model not found".into(),
                },
            ),
        ];
        for (status, expected) in cases {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .respond_with(ResponseTemplate::new(status).set_body_raw(
                    r#"{"error":{"message":"model not found"}}"#,
                    "application/json",
                ))
                .mount(&server)
                .await;
            let (result, _) = run(&provider(&server, None)).await;
            assert_eq!(result.unwrap_err(), expected);
        }
    }

    #[tokio::test]
    async fn empty_answer_is_an_error() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(200).set_body_raw(sse_body(&[]), "text/event-stream"),
            )
            .mount(&server)
            .await;
        let (result, _) = run(&provider(&server, None)).await;
        assert!(matches!(result, Err(ProviderError::InvalidResponse(_))));
    }

    #[test]
    fn debug_hides_the_api_key() {
        let config = OpenAiCompatConfig {
            base_url: "https://api.example.com/v1".into(),
            model: "m".into(),
            api_key: Some("sk-secret".into()),
        };
        let shown = format!("{:?}", OpenAiCompat::new(config).unwrap());
        assert!(!shown.contains("sk-secret"), "{shown}");
    }

    #[test]
    fn prompt_mentions_both_languages() {
        let prompt = system_prompt(&request());
        assert!(prompt.contains("into Spanish") && prompt.contains("into English"));
    }
}
