//! Arma el orquestador con los proveedores disponibles. En el prototipo hay uno solo, configurado
//! por variables de entorno; la configuración real (config.toml y Administrador de credenciales)
//! llega en la fase 2.

use std::env;
use std::sync::Arc;

use tikray_core::{Lang, Orchestrator, TranslateRequest};
use tikray_providers::openai_compat::{OpenAiCompat, OpenAiCompatConfig};
use tokio::runtime::Handle;

const DEFAULT_BASE_URL: &str = "https://api.openai.com/v1";

/// Devuelve `None` si no hay proveedor configurado. Variables:
/// - `TIKRAY_LLM_MODEL` (obligatoria): nombre del modelo.
/// - `TIKRAY_LLM_BASE_URL`: por defecto la de OpenAI.
/// - `TIKRAY_LLM_API_KEY`: no se pide para servidores locales como Ollama.
pub fn orchestrator(runtime: Handle) -> Option<Arc<Orchestrator>> {
    let var = |name| {
        env::var(name)
            .ok()
            .filter(|value: &String| !value.trim().is_empty())
    };
    let Some(model) = var("TIKRAY_LLM_MODEL") else {
        eprintln!("[traducción] sin proveedor: falta TIKRAY_LLM_MODEL");
        return None;
    };
    let config = OpenAiCompatConfig {
        base_url: var("TIKRAY_LLM_BASE_URL").unwrap_or_else(|| DEFAULT_BASE_URL.into()),
        model,
        api_key: var("TIKRAY_LLM_API_KEY"),
    };
    // El Debug de la configuración oculta la API key.
    eprintln!("[traducción] {config:?}");
    match OpenAiCompat::new(config) {
        Ok(provider) => Some(Arc::new(Orchestrator::new(
            runtime,
            vec![Arc::new(provider)],
        ))),
        Err(error) => {
            eprintln!("[traducción] {error}");
            None
        }
    }
}

/// Al español lo que viene en otro idioma y al inglés lo que ya está en español. Los idiomas
/// serán configurables en H6.
pub fn request(text: String) -> TranslateRequest {
    TranslateRequest {
        source: tikray_core::detect::detect(&text),
        text,
        target: Lang::Spanish,
        alternate: Some(Lang::English),
    }
}
