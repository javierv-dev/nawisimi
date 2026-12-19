use std::sync::Arc;

use crate::ProviderError;

/// Qué traducir. Los idiomas van como nombres en inglés ("Spanish") mientras no exista `Lang`
/// (fase 2): los modelos de lenguaje los entienden directo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslateRequest {
    pub text: String,
    pub target: String,
    /// Idioma de destino si el texto ya está en `target`. Así, un hispanohablante traduce al
    /// español lo que lee y al inglés lo que escribe, con el mismo atajo.
    pub alternate: Option<String>,
}

/// Lo que se sabe de un proveedor mientras traduce. Lo emite el orquestador, no el proveedor: así
/// ningún proveedor puede olvidar `Started` o el cierre.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranslateEvent {
    Started,
    /// Fragmento nuevo del texto, para proveedores con streaming. Se concatena a los anteriores.
    Delta(String),
    /// Traducción completa. Reemplaza lo acumulado con los `Delta`.
    Done {
        text: String,
    },
    Failed(ProviderError),
}

/// Por dónde un proveedor con streaming entrega los fragmentos a medida que llegan.
#[derive(Clone)]
pub struct DeltaSink(Arc<dyn Fn(String) + Send + Sync>);

impl DeltaSink {
    pub fn new(send: impl Fn(String) + Send + Sync + 'static) -> Self {
        Self(Arc::new(send))
    }

    /// Un sumidero que descarta todo, para pruebas o proveedores sin streaming.
    pub fn discard() -> Self {
        Self::new(|_| {})
    }

    pub fn send(&self, delta: impl Into<String>) {
        (self.0)(delta.into());
    }
}

#[async_trait::async_trait]
pub trait TranslateProvider: Send + Sync {
    fn id(&self) -> &'static str;
    fn display_name(&self) -> &str;

    /// Traduce y devuelve el texto completo. Los proveedores con streaming también envían cada
    /// fragmento por `deltas`. No reciben un token de cancelación: el orquestador cancela
    /// descartando el future, lo que corta también la conexión HTTP.
    async fn translate(
        &self,
        request: &TranslateRequest,
        deltas: &DeltaSink,
    ) -> Result<String, ProviderError>;
}
