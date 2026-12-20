use std::fmt;

use thiserror::Error;

use crate::Lang;

/// Error de un proveedor. Distingue los casos para que la interfaz muestre un mensaje útil.
/// Es `Clone` porque viaja dentro de `TranslateEvent::Failed`.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProviderError {
    /// Falta un dato de configuración o es inválido (URL, modelo…).
    #[error("configuración inválida: {0}")]
    Config(String),
    #[error("error de red: {0}")]
    Network(String),
    /// El servicio rechazó la API key.
    #[error("el servicio rechazó la API key")]
    Auth,
    #[error("se alcanzó el límite de uso del servicio")]
    RateLimited,
    /// Otro error HTTP, con el mensaje que devolvió el servicio.
    #[error("el servicio respondió {status}: {message}")]
    Api { status: u16, message: String },
    #[error("respuesta inválida: {0}")]
    InvalidResponse(String),
    /// El servicio no trabaja con ese idioma.
    #[error("el servicio no admite el idioma «{0}»")]
    UnsupportedLang(Lang),
    /// Falta un componente de Windows. La interfaz puede ofrecer abrir la configuración.
    #[error("{}", not_installed_message(*.component, *.lang))]
    NotInstalled {
        component: Component,
        lang: Option<Lang>,
    },
    #[error("la imagen supera {max} píxeles por lado")]
    ImageTooLarge { max: u32 },
    /// Otro error del sistema operativo.
    #[error("error del sistema: {0}")]
    System(String),
}

/// Componente de Windows que puede faltar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Component {
    /// Paquete de idioma con OCR (Configuración > Hora e idioma > Idioma).
    OcrLanguage,
    /// Voz para leer en voz alta (Configuración > Hora e idioma > Voz).
    Voice,
}

fn not_installed_message(component: Component, lang: Option<Lang>) -> String {
    let for_lang = lang
        .map(|lang| format!(" para «{lang}»"))
        .unwrap_or_default();
    match component {
        Component::OcrLanguage => format!(
            "falta el paquete de OCR de Windows{for_lang}; agrégalo en Configuración > Hora e \
             idioma > Idioma"
        ),
        Component::Voice => format!(
            "falta una voz de Windows{for_lang}; agrégala en Configuración > Hora e idioma > Voz"
        ),
    }
}

impl fmt::Display for Component {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::OcrLanguage => "OCR",
            Self::Voice => "voz",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn not_installed_says_where_to_install() {
        let error = ProviderError::NotInstalled {
            component: Component::Voice,
            lang: Some(Lang::English),
        };
        let message = error.to_string();
        assert!(message.contains("«en»") && message.contains("Hora e idioma > Voz"));
    }
}
