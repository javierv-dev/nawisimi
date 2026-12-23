use std::sync::{Arc, Mutex, PoisonError};

use tokio::runtime::Handle;
use tokio_util::sync::CancellationToken;

use crate::{DeltaSink, ProviderError, TranslateEvent, TranslateProvider, TranslateRequest};

/// Identifica una petición. La interfaz descarta los `Update` de peticiones viejas que lleguen
/// tarde (un fragmento ya en camino cuando se canceló).
pub type RequestId = u64;

/// Un evento de un proveedor, etiquetado con la petición y el proveedor que lo produjo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    pub request: RequestId,
    pub provider: &'static str,
    pub event: TranslateEvent,
}

/// Consulta a todos los proveedores en paralelo, una tarea de tokio por proveedor. Una petición
/// nueva cancela la anterior.
pub struct Orchestrator {
    runtime: Handle,
    providers: Vec<Arc<dyn TranslateProvider>>,
    current: Mutex<(RequestId, CancellationToken)>,
}

impl Orchestrator {
    pub fn new(runtime: Handle, providers: Vec<Arc<dyn TranslateProvider>>) -> Self {
        Self {
            runtime,
            providers,
            current: Mutex::new((0, CancellationToken::new())),
        }
    }

    pub fn providers(&self) -> &[Arc<dyn TranslateProvider>] {
        &self.providers
    }

    /// Cancela la petición en curso y lanza `request` en todos los proveedores. `on_update` se
    /// llama desde los hilos de tokio con cada evento.
    pub fn translate(
        &self,
        request: TranslateRequest,
        on_update: impl Fn(Update) + Send + Sync + 'static,
    ) -> RequestId {
        let (id, token) = {
            let mut current = self.current.lock().unwrap_or_else(PoisonError::into_inner);
            current.1.cancel();
            *current = (current.0 + 1, CancellationToken::new());
            (current.0, current.1.clone())
        };
        let on_update: Arc<dyn Fn(Update) + Send + Sync> = Arc::new(on_update);

        for provider in &self.providers {
            let provider = provider.clone();
            // Cada servicio recibe solo los idiomas que admite. El de origen puede venir de la
            // detección, que se equivoca: si no lo admite, se le pasa como desconocido.
            let request = TranslateRequest {
                source: request.source.filter(|lang| provider.supports(*lang)),
                alternate: request.alternate.filter(|lang| provider.supports(*lang)),
                ..request.clone()
            };
            let token = token.clone();
            let emit = {
                let on_update = on_update.clone();
                let token = token.clone();
                let provider_id = provider.id();
                // Nada sale después de cancelar, ni siquiera un fragmento que ya estaba en camino.
                move |event| {
                    if !token.is_cancelled() {
                        on_update(Update {
                            request: id,
                            provider: provider_id,
                            event,
                        });
                    }
                }
            };
            self.runtime.spawn(async move {
                // Un destino que el servicio no admite se informa en su tarjeta sin llamarlo.
                let target = request.effective_target();
                if !provider.supports(target) {
                    emit(TranslateEvent::Failed(ProviderError::UnsupportedLang(
                        target,
                    )));
                    return;
                }
                emit(TranslateEvent::Started);
                let deltas = {
                    let emit = emit.clone();
                    DeltaSink::new(move |delta| emit(TranslateEvent::Delta(delta)))
                };
                // Descartar el future del proveedor cancela su trabajo (y corta la conexión HTTP).
                let result = tokio::select! {
                    biased;
                    () = token.cancelled() => return,
                    result = provider.translate(&request, &deltas) => result,
                };
                emit(match result {
                    Ok(text) => TranslateEvent::Done { text },
                    Err(error) => TranslateEvent::Failed(error),
                });
            });
        }
        id
    }

    /// Cancela la petición en curso, si hay una.
    pub fn cancel(&self) {
        self.current
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .1
            .cancel();
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::time::{Duration, Instant};

    use tokio::sync::mpsc;
    use tokio::time::{sleep, timeout};

    use super::*;
    use crate::Lang;

    /// Proveedor falso: envía `chunks` como fragmentos con `pause` entre cada uno, o falla.
    struct Fake {
        id: &'static str,
        chunks: Vec<&'static str>,
        pause: Duration,
        fail: bool,
        rejects: Option<Lang>,
    }

    #[async_trait::async_trait]
    impl TranslateProvider for Fake {
        fn id(&self) -> &'static str {
            self.id
        }

        fn display_name(&self) -> &str {
            self.id
        }

        fn supports(&self, lang: Lang) -> bool {
            self.rejects != Some(lang)
        }

        async fn translate(
            &self,
            _: &TranslateRequest,
            deltas: &DeltaSink,
        ) -> Result<String, ProviderError> {
            let mut text = String::new();
            for chunk in &self.chunks {
                sleep(self.pause).await;
                deltas.send(*chunk);
                text.push_str(chunk);
            }
            if self.fail {
                return Err(ProviderError::Auth);
            }
            Ok(text)
        }
    }

    fn fake(id: &'static str, chunks: Vec<&'static str>, pause_ms: u64) -> Arc<Fake> {
        Arc::new(Fake {
            id,
            chunks,
            pause: Duration::from_millis(pause_ms),
            fail: false,
            rejects: None,
        })
    }

    fn request() -> TranslateRequest {
        TranslateRequest {
            text: "hola".into(),
            source: Some(Lang::Spanish),
            target: Lang::English,
            alternate: None,
        }
    }

    fn orchestrator(providers: Vec<Arc<dyn TranslateProvider>>) -> Orchestrator {
        Orchestrator::new(Handle::current(), providers)
    }

    /// Lanza `request` y devuelve el canal por donde llegan los eventos.
    fn start(orchestrator: &Orchestrator) -> (RequestId, mpsc::UnboundedReceiver<Update>) {
        let (sender, receiver) = mpsc::unbounded_channel();
        let id = orchestrator.translate(request(), move |update| {
            let _ = sender.send(update);
        });
        (id, receiver)
    }

    /// Junta los eventos hasta que `finished` proveedores terminen (Done o Failed).
    async fn collect(
        receiver: &mut mpsc::UnboundedReceiver<Update>,
        finished: usize,
    ) -> Vec<Update> {
        let mut updates = Vec::new();
        let mut done = 0;
        while done < finished {
            let update = timeout(Duration::from_secs(5), receiver.recv())
                .await
                .unwrap()
                .unwrap();
            if matches!(
                update.event,
                TranslateEvent::Done { .. } | TranslateEvent::Failed(_)
            ) {
                done += 1;
            }
            updates.push(update);
        }
        updates
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn streams_deltas_in_order_then_done() {
        let orchestrator = orchestrator(vec![fake("a", vec!["Hel", "lo"], 5)]);
        let (id, mut receiver) = start(&orchestrator);
        let events: Vec<_> = collect(&mut receiver, 1)
            .await
            .into_iter()
            .inspect(|update| assert_eq!((update.request, update.provider), (id, "a")))
            .map(|update| update.event)
            .collect();
        assert_eq!(
            events,
            [
                TranslateEvent::Started,
                TranslateEvent::Delta("Hel".into()),
                TranslateEvent::Delta("lo".into()),
                TranslateEvent::Done {
                    text: "Hello".into()
                },
            ]
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn providers_run_in_parallel() {
        let orchestrator = orchestrator(vec![fake("a", vec!["x"], 200), fake("b", vec!["y"], 200)]);
        let start_time = Instant::now();
        let (_, mut receiver) = start(&orchestrator);
        collect(&mut receiver, 2).await;
        // En serie tardarían 400 ms.
        assert!(start_time.elapsed() < Duration::from_millis(350));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn failure_is_reported_and_others_continue() {
        let failing = Arc::new(Fake {
            id: "bad",
            chunks: vec![],
            pause: Duration::ZERO,
            fail: true,
            rejects: None,
        });
        let orchestrator = orchestrator(vec![failing, fake("good", vec!["ok"], 5)]);
        let (_, mut receiver) = start(&orchestrator);
        let updates = collect(&mut receiver, 2).await;
        let last = |provider| {
            updates
                .iter()
                .rev()
                .find(|update| update.provider == provider)
                .map(|update| update.event.clone())
        };
        assert_eq!(
            last("bad"),
            Some(TranslateEvent::Failed(ProviderError::Auth))
        );
        assert_eq!(
            last("good"),
            Some(TranslateEvent::Done { text: "ok".into() })
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn new_request_cancels_the_previous_one() {
        let orchestrator = orchestrator(vec![fake("a", vec!["1", "2", "3", "4"], 50)]);
        let (first, mut first_events) = start(&orchestrator);
        sleep(Duration::from_millis(70)).await;
        let (second, mut second_events) = start(&orchestrator);
        assert_ne!(first, second);

        let updates = collect(&mut second_events, 1).await;
        assert!(updates.iter().all(|update| update.request == second));

        // La primera se cortó tras uno o dos fragmentos y nunca terminó.
        sleep(Duration::from_millis(100)).await;
        let mut first_updates = Vec::new();
        while let Ok(update) = first_events.try_recv() {
            first_updates.push(update.event);
        }
        assert!(first_updates.len() < 4, "{first_updates:?}");
        assert!(
            !first_updates
                .iter()
                .any(|event| matches!(event, TranslateEvent::Done { .. }))
        );
    }

    fn picky(rejects: Lang) -> Arc<Fake> {
        Arc::new(Fake {
            id: "picky",
            chunks: vec!["ok"],
            pause: Duration::ZERO,
            fail: false,
            rejects: Some(rejects),
        })
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn unsupported_target_fails_without_calling_the_provider() {
        let orchestrator = orchestrator(vec![picky(Lang::English)]);
        let (_, mut receiver) = start(&orchestrator);
        let events: Vec<_> = collect(&mut receiver, 1)
            .await
            .into_iter()
            .map(|update| update.event)
            .collect();
        assert_eq!(
            events,
            [TranslateEvent::Failed(ProviderError::UnsupportedLang(
                Lang::English
            ))]
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn unsupported_source_is_passed_as_unknown() {
        // La petición dice que el texto está en español; este servicio no lo admite, pero
        // traducir al inglés sí: debe traducir igual.
        let orchestrator = orchestrator(vec![picky(Lang::Spanish)]);
        let (_, mut receiver) = start(&orchestrator);
        let updates = collect(&mut receiver, 1).await;
        assert_eq!(
            updates.last().map(|update| update.event.clone()),
            Some(TranslateEvent::Done { text: "ok".into() })
        );
    }
}
