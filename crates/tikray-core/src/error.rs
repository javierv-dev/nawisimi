use thiserror::Error;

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
}
