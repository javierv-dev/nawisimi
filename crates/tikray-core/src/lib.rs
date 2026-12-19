//! Tipos del dominio y contratos de los proveedores. No conoce Windows, la interfaz ni HTTP.

pub mod error;
pub mod orchestrator;
pub mod translate;

pub use error::ProviderError;
pub use orchestrator::{Orchestrator, RequestId, Update};
pub use translate::{DeltaSink, TranslateEvent, TranslateProvider, TranslateRequest};
