//! Tipos del dominio y contratos de los proveedores. No conoce Windows, la interfaz ni HTTP.

pub mod descriptor;
pub mod detect;
pub mod error;
pub mod lang;
pub mod ocr;
pub mod orchestrator;
pub mod settings_schema;
pub mod translate;
pub mod tts;

pub use descriptor::ProviderDescriptor;
pub use error::{Component, ProviderError};
pub use lang::Lang;
pub use orchestrator::{Orchestrator, RequestId, Update};
pub use translate::{DeltaSink, TranslateEvent, TranslateProvider, TranslateRequest};
