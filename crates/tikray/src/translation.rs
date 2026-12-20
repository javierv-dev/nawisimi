//! Arma las peticiones de traducción con los idiomas de la configuración.

use tikray_core::TranslateRequest;

use crate::app;

/// Petición para `text`: idioma de origen detectado (si hay certeza), destino y alternativo de la
/// configuración.
pub fn request(text: String) -> TranslateRequest {
    let config = app::core().config();
    TranslateRequest {
        source: tikray_core::detect::detect(&text),
        text,
        target: config.target_lang,
        alternate: config.alternate(),
    }
}
