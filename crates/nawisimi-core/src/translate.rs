use std::fmt;
use std::sync::Arc;

use crate::{Lang, ProviderError};

/// Qué traducir.
#[derive(Clone, PartialEq, Eq)]
pub struct TranslateRequest {
    pub text: String,
    /// Idioma del texto si se conoce (elegido o detectado); `None` deja que el servicio lo deduzca.
    pub source: Option<Lang>,
    pub target: Lang,
    /// Idioma de destino si el texto ya está en `target`. Así, un hispanohablante traduce al
    /// español lo que lee y al inglés lo que escribe, con el mismo atajo.
    pub alternate: Option<Lang>,
}

impl TranslateRequest {
    /// El destino real: `alternate` si se sabe que el texto ya está en `target`. Para los servicios
    /// que no deciden solos (todos menos los modelos de lenguaje).
    pub fn effective_target(&self) -> Lang {
        match (self.source, self.alternate) {
            (Some(source), Some(alternate)) if source == self.target => alternate,
            _ => self.target,
        }
    }
}

/// Sin el texto: lo que el usuario traduce no debe llegar a los logs.
impl fmt::Debug for TranslateRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TranslateRequest")
            .field("chars", &self.text.chars().count())
            .field("source", &self.source)
            .field("target", &self.target)
            .field("alternate", &self.alternate)
            .finish()
    }
}

/// Lo que se sabe de un proveedor mientras traduce. Lo emite el orquestador, no el proveedor: así
/// ningún proveedor puede olvidar `Started` o el cierre.
#[derive(Clone, PartialEq, Eq)]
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

/// Sin el texto, por la misma razón que `TranslateRequest`.
impl fmt::Debug for TranslateEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Started => f.write_str("Started"),
            Self::Delta(text) => write!(f, "Delta({} caracteres)", text.chars().count()),
            Self::Done { text } => write!(f, "Done({} caracteres)", text.chars().count()),
            Self::Failed(error) => write!(f, "Failed({error:?})"),
        }
    }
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

    /// Si el servicio trabaja con `lang`. El orquestador no le pide destinos que no admite, y si
    /// no admite el idioma de origen se lo pasa como desconocido.
    fn supports(&self, _lang: Lang) -> bool {
        true
    }

    /// Traduce y devuelve el texto completo. Los proveedores con streaming también envían cada
    /// fragmento por `deltas`. No reciben un token de cancelación: el orquestador cancela
    /// descartando el future, lo que corta también la conexión HTTP.
    async fn translate(
        &self,
        request: &TranslateRequest,
        deltas: &DeltaSink,
    ) -> Result<String, ProviderError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(source: Option<Lang>, alternate: Option<Lang>) -> TranslateRequest {
        TranslateRequest {
            text: "texto privado".into(),
            source,
            target: Lang::Spanish,
            alternate,
        }
    }

    #[test]
    fn effective_target_swaps_only_when_text_is_already_in_target() {
        let (es, en, fr) = (Lang::Spanish, Lang::English, Lang::French);
        assert_eq!(request(Some(es), Some(en)).effective_target(), en);
        assert_eq!(request(Some(fr), Some(en)).effective_target(), es);
        assert_eq!(request(None, Some(en)).effective_target(), es);
        assert_eq!(request(Some(es), None).effective_target(), es);
    }

    #[test]
    fn debug_hides_the_text() {
        let shown = format!(
            "{:?} {:?}",
            request(None, None),
            TranslateEvent::Done {
                text: "texto privado".into()
            }
        );
        assert!(!shown.contains("privado"), "{shown}");
    }
}
