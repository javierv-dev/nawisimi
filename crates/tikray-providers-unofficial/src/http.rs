//! Piezas HTTP compartidas por los proveedores de este crate. Es copia propia y no depende de
//! `tikray-providers`: ningún adaptador depende de otro.

use std::time::Duration;

use reqwest::StatusCode;
use serde_json::Value;
use tikray_core::{Lang, ProviderError, TranslateRequest};

/// Cliente con límite de tiempo total: estas respuestas no llegan en streaming.
pub(crate) fn client() -> Result<reqwest::Client, ProviderError> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|error| ProviderError::Config(error.to_string()))
}

/// Convierte un error de reqwest. Sin la URL: puede llevar el texto del usuario en la consulta.
pub(crate) fn network_error(error: reqwest::Error) -> ProviderError {
    ProviderError::Network(error.without_url().to_string())
}

/// Error de un estado HTTP que no es de éxito. No lee el cuerpo: puede repetir el texto enviado.
pub(crate) fn status_error(status: StatusCode) -> ProviderError {
    if status == StatusCode::TOO_MANY_REQUESTS {
        return ProviderError::RateLimited;
    }
    ProviderError::Api {
        status: status.as_u16(),
        message: status
            .canonical_reason()
            .unwrap_or("sin descripción")
            .to_owned(),
    }
}

/// Lee el JSON de una respuesta. El mensaje de error solo dice dónde falló: los errores de
/// serde_json por tipo repiten el valor recibido, que sería parte de la traducción.
pub(crate) fn parse_json(bytes: &[u8]) -> Result<Value, ProviderError> {
    serde_json::from_slice(bytes).map_err(|error| {
        ProviderError::InvalidResponse(format!(
            "el servicio no devolvió JSON válido (línea {}, columna {})",
            error.line(),
            error.column()
        ))
    })
}

/// Base de un servicio: la de por defecto, o la que el usuario puso en la configuración (para
/// pruebas), sin la barra final. Solo acepta `http` y `https`.
pub(crate) fn base_url(custom: Option<&str>, default: &str) -> Result<String, ProviderError> {
    let url = custom.unwrap_or(default).trim().trim_end_matches('/');
    let valid = reqwest::Url::parse(url)
        .map(|parsed| matches!(parsed.scheme(), "http" | "https") && parsed.host().is_some())
        .unwrap_or(false);
    if valid {
        Ok(url.to_owned())
    } else {
        Err(ProviderError::Config(
            "la URL base debe empezar con http:// o https://".into(),
        ))
    }
}

/// Resultado de una llamada de traducción: el texto y el idioma de origen que detectó el servicio.
pub(crate) struct Translated {
    pub text: String,
    pub detected: Option<Lang>,
}

/// Traduce al destino real y, si el servicio detecta que el texto ya estaba en `target` y hay
/// `alternate`, repite la llamada hacia el alternativo. Es la misma lógica que DeepL: solo se
/// necesita cuando el origen no se conocía de antemano.
pub(crate) async fn translate_with_alternate<F, Fut>(
    request: &TranslateRequest,
    translate: F,
) -> Result<String, ProviderError>
where
    F: Fn(Lang) -> Fut,
    Fut: Future<Output = Result<Translated, ProviderError>>,
{
    let target = request.effective_target();
    let first = translate(target).await?;
    if request.source.is_none()
        && target == request.target
        && first.detected == Some(request.target)
        && let Some(alternate) = request.alternate.filter(|alternate| *alternate != target)
    {
        return Ok(translate(alternate).await?.text);
    }
    Ok(first.text)
}
