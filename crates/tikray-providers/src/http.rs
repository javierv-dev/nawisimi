use std::time::Duration;

use tikray_core::ProviderError;

/// Cliente HTTP con tiempos de espera. Sin límite de tiempo total: una respuesta en streaming puede
/// durar lo que tarde el modelo, mientras siga llegando algo.
pub fn client() -> Result<reqwest::Client, ProviderError> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(60))
        .build()
        .map_err(|error| ProviderError::Config(error.to_string()))
}

/// Convierte un error de reqwest. Sin la URL: puede llevar datos en la consulta.
pub(crate) fn network_error(error: reqwest::Error) -> ProviderError {
    ProviderError::Network(error.without_url().to_string())
}
