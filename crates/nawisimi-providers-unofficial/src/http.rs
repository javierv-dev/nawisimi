//! Piezas HTTP compartidas por los proveedores de este crate. Es copia propia y no depende de
//! `nawisimi-providers`: ningún adaptador depende de otro.

use std::time::Duration;

use nawisimi_core::{Lang, ProviderError, TranslateRequest};
use reqwest::StatusCode;
use serde_json::Value;

/// Destinos que nunca pasan por el proxy: un servidor local no es alcanzable desde él.
const NO_PROXY_HOSTS: &str = "localhost,127.0.0.1,::1";

/// Cliente con límite de tiempo total: estas respuestas no llegan en streaming.
///
/// Con `proxy_url` (el proxy global de la app), el tráfico pasa por él salvo el que va a
/// `localhost`, `127.0.0.1` o `::1`. Sin él, reqwest usa el proxy del sistema. Un texto en blanco
/// cuenta como «sin proxy».
pub(crate) fn client(proxy_url: Option<&str>) -> Result<reqwest::Client, ProviderError> {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30));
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
    // El error de build no se muestra tal cual: podría repetir la URL del proxy.
    builder
        .build()
        .map_err(|_| ProviderError::Config("no se pudo crear el cliente HTTP".into()))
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn builds_with_and_without_proxy() {
        assert!(client(None).is_ok());
        assert!(client(Some("   ")).is_ok());
        assert!(client(Some("http://127.0.0.1:7890")).is_ok());
        // Sin la feature `socks` de reqwest, esto falla al construir.
        assert!(client(Some("socks5://127.0.0.1:1080")).is_ok());
    }

    #[test]
    fn invalid_proxy_url_does_not_leak_it() {
        let error = client(Some("::clave-secreta::")).unwrap_err().to_string();
        assert!(!error.contains("clave-secreta"), "{error}");
    }
}
