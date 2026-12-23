//! Qué motor de OCR se usa y qué pasa si falla. Es parte de la raíz de composición: el núcleo y los
//! adaptadores no se conocen entre sí, y quien los junta es el binario (decisión 0011).
//!
//! El OCR de Windows es el motor por defecto y el respaldo. Con PaddleOCR elegido, cualquier
//! falla (falta el motor o un modelo, el procesador no tiene AVX2, un error de ONNX Runtime, el
//! motor no responde) repite la misma captura con el OCR de Windows: el usuario tiene su texto y
//! solo se entera, sin bloqueos, por un aviso en la ventana. Lo mismo si PaddleOCR responde bien
//! pero sin texto (su filtro de confianza puede descartar todo lo que leyó): el OCR de Windows
//! todavía puede leer algo.

use nawisimi_core::ocr::{OcrImage, OcrProvider, OcrResult};
use nawisimi_core::{Lang, ProviderError};
use nawisimi_ocr_paddle::{PaddleOcr, Unavailable};
use nawisimi_platform_windows::ocr::WindowsOcr;
use nawisimi_storage::OcrEngine;

use crate::app::error_kind;

/// Lo que salió de reconocer una captura.
#[derive(Debug)]
pub struct Recognition {
    pub result: Result<OcrResult, ProviderError>,
    /// Se eligió PaddleOCR pero falló: `result` es del OCR de Windows.
    pub used_fallback: bool,
}

/// ¿El resultado no tiene texto (ninguna línea, o solo líneas en blanco)?
fn is_blank(result: &OcrResult) -> bool {
    result.lines.iter().all(|line| line.text.trim().is_empty())
}

/// Reconoce con `primary` y, si falla o no devuelve texto, repite con `fallback`. Si los dos fallan,
/// el error es el del respaldo: es el motor que siempre debería funcionar y su error (por ejemplo,
/// falta un paquete de idioma) es el que el usuario puede arreglar. Si `primary` respondió sin texto
/// y el respaldo falla, vale la respuesta de `primary`: no hubo ningún error que mostrar.
pub async fn recognize_with_fallback(
    primary: &dyn OcrProvider,
    fallback: &dyn OcrProvider,
    image: &OcrImage,
    lang: Option<Lang>,
) -> Recognition {
    match primary.recognize(image, lang).await {
        Ok(result) if !is_blank(&result) => Recognition {
            result: Ok(result),
            used_fallback: false,
        },
        Ok(blank) => {
            tracing::info!(
                engine = primary.id(),
                "el motor de OCR elegido no devolvió texto; se prueba con el de Windows"
            );
            match fallback.recognize(image, lang).await {
                Ok(result) => Recognition {
                    result: Ok(result),
                    used_fallback: true,
                },
                Err(error) => {
                    tracing::warn!(
                        kind = error_kind(&error),
                        "el OCR de Windows tampoco pudo leer la captura"
                    );
                    Recognition {
                        result: Ok(blank),
                        used_fallback: false,
                    }
                }
            }
        }
        Err(error) => {
            tracing::warn!(
                engine = primary.id(),
                kind = error_kind(&error),
                "falló el motor de OCR elegido; se usa el OCR de Windows"
            );
            Recognition {
                result: fallback.recognize(image, lang).await,
                used_fallback: true,
            }
        }
    }
}

/// Los dos motores. Vive en `AppCore` toda la ejecución.
pub struct OcrService {
    windows: WindowsOcr,
    paddle: PaddleOcr,
}

impl OcrService {
    pub fn new() -> Self {
        Self {
            windows: WindowsOcr::new(),
            paddle: PaddleOcr::new(),
        }
    }

    /// Reconoce el texto de `image` con el motor elegido, en el idioma del perfil de Windows.
    pub async fn recognize(&self, engine: OcrEngine, image: &OcrImage) -> Recognition {
        match engine {
            OcrEngine::Windows => Recognition {
                result: self.windows.recognize(image, None).await,
                used_fallback: false,
            },
            OcrEngine::Paddle => {
                recognize_with_fallback(&self.paddle, &self.windows, image, None).await
            }
        }
    }

    /// Por qué PaddleOCR no puede funcionar en este equipo, o `None` si puede. No lanza nada.
    pub fn paddle_unavailable(&self) -> Option<Unavailable> {
        self.paddle.unavailable()
    }

    /// Avisa que se eligió `engine`: al volver al OCR de Windows, el motor de PaddleOCR se cierra
    /// ya y devuelve su memoria, sin esperar a su cierre por inactividad.
    pub fn engine_changed(&self, engine: OcrEngine) {
        if engine == OcrEngine::Windows {
            self.paddle.shutdown();
        }
    }

    /// Cierra el motor de PaddleOCR. Se llama al salir, antes de que el actualizador de Velopack
    /// reemplace la carpeta de la app.
    pub fn shutdown(&self) {
        self.paddle.shutdown();
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use nawisimi_core::ocr::OcrLine;

    use super::*;

    /// Un motor de mentira que devuelve lo que se le indica y cuenta cuántas veces lo llamaron.
    struct Fake {
        id: &'static str,
        outcome: Mutex<Result<String, ProviderError>>,
        calls: AtomicUsize,
    }

    impl Fake {
        fn ok(id: &'static str, text: &str) -> Self {
            Self::new(id, Ok(text.to_owned()))
        }

        fn failing(id: &'static str, error: ProviderError) -> Self {
            Self::new(id, Err(error))
        }

        fn new(id: &'static str, outcome: Result<String, ProviderError>) -> Self {
            Self {
                id,
                outcome: Mutex::new(outcome),
                calls: AtomicUsize::new(0),
            }
        }

        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    #[async_trait::async_trait]
    impl OcrProvider for Fake {
        fn id(&self) -> &'static str {
            self.id
        }

        fn display_name(&self) -> &str {
            "falso"
        }

        fn returns_boxes(&self) -> bool {
            false
        }

        fn available_langs(&self) -> Vec<Lang> {
            Vec::new()
        }

        async fn recognize(
            &self,
            _image: &OcrImage,
            _lang: Option<Lang>,
        ) -> Result<OcrResult, ProviderError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.outcome.lock().unwrap().clone().map(|text| OcrResult {
                // Un texto vacío es un resultado sin ninguna línea.
                lines: if text.is_empty() {
                    Vec::new()
                } else {
                    vec![OcrLine { text, bounds: None }]
                },
                lang: None,
            })
        }
    }

    fn image() -> OcrImage {
        OcrImage::new(2, 2, vec![0; 16]).unwrap()
    }

    #[tokio::test]
    async fn the_chosen_engine_is_used_when_it_works() {
        let paddle = Fake::ok("paddle-ocr", "de PaddleOCR");
        let windows = Fake::ok("windows-ocr", "de Windows");
        let found = recognize_with_fallback(&paddle, &windows, &image(), None).await;
        assert_eq!(found.result.unwrap().text(), "de PaddleOCR");
        assert!(!found.used_fallback);
        assert_eq!(
            windows.calls(),
            0,
            "el respaldo no se toca si no hace falta"
        );
    }

    #[tokio::test]
    async fn any_failure_of_the_chosen_engine_falls_back_to_windows() {
        let failures = [
            ProviderError::System("falló PaddleOCR: boom".into()),
            ProviderError::System("el procesador no admite AVX2, que PaddleOCR necesita".into()),
            ProviderError::System("PaddleOCR no está instalado".into()),
            ProviderError::UnsupportedLang(Lang::Japanese),
            ProviderError::ImageTooLarge { max: 8192 },
            ProviderError::InvalidResponse("respuesta no válida".into()),
        ];
        for error in failures {
            let paddle = Fake::failing("paddle-ocr", error.clone());
            let windows = Fake::ok("windows-ocr", "de Windows");
            let found = recognize_with_fallback(&paddle, &windows, &image(), None).await;
            assert_eq!(found.result.unwrap().text(), "de Windows", "{error:?}");
            assert!(found.used_fallback, "{error:?}");
            assert_eq!((paddle.calls(), windows.calls()), (1, 1));
        }
    }

    #[tokio::test]
    async fn an_answer_without_text_from_the_chosen_engine_is_retried_with_windows() {
        // Sin líneas (el filtro de confianza las descartó) y con solo líneas en blanco.
        for blank in ["", "   \n "] {
            let paddle = Fake::ok("paddle-ocr", blank);
            let windows = Fake::ok("windows-ocr", "de Windows");
            let found = recognize_with_fallback(&paddle, &windows, &image(), None).await;
            assert_eq!(found.result.unwrap().text(), "de Windows", "{blank:?}");
            assert!(found.used_fallback, "{blank:?}");
            assert_eq!((paddle.calls(), windows.calls()), (1, 1));
        }
    }

    #[tokio::test]
    async fn when_windows_cannot_improve_a_blank_answer_the_blank_one_stands() {
        let paddle = Fake::ok("paddle-ocr", "");
        let windows = Fake::failing(
            "windows-ocr",
            ProviderError::NotInstalled {
                component: nawisimi_core::Component::OcrLanguage,
                lang: None,
            },
        );
        let found = recognize_with_fallback(&paddle, &windows, &image(), None).await;
        // No hubo ningún error del motor elegido: no se muestra el de Windows ni el aviso.
        assert!(found.result.unwrap().lines.is_empty());
        assert!(!found.used_fallback);
    }

    #[tokio::test]
    async fn when_both_fail_the_error_is_the_one_from_windows() {
        let paddle = Fake::failing("paddle-ocr", ProviderError::System("de Paddle".into()));
        let windows = Fake::failing(
            "windows-ocr",
            ProviderError::NotInstalled {
                component: nawisimi_core::Component::OcrLanguage,
                lang: None,
            },
        );
        let found = recognize_with_fallback(&paddle, &windows, &image(), None).await;
        assert!(matches!(
            found.result,
            Err(ProviderError::NotInstalled { .. })
        ));
        assert!(found.used_fallback);
    }

    #[tokio::test]
    async fn choosing_windows_never_touches_paddle() {
        // `OcrService` no se puede armar con motores falsos; esto comprueba que con Windows no hay
        // aviso de respaldo ni se lanza nada: el motor de PaddleOCR no existe en la prueba.
        let service = OcrService::new();
        let found = service.recognize(OcrEngine::Windows, &image()).await;
        assert!(!found.used_fallback);
    }

    #[test]
    fn the_config_ids_of_the_engines_are_the_ids_of_their_providers() {
        assert_eq!(OcrEngine::Windows.id(), nawisimi_platform_windows::ocr::ID);
        assert_eq!(OcrEngine::Paddle.id(), nawisimi_ocr_paddle::ID);
    }

    #[test]
    fn going_back_to_windows_closes_paddle_and_the_other_choice_does_not() {
        let service = OcrService::new();
        // Sin motor lanzado no hay nada que cerrar, pero no debe fallar ni bloquear.
        service.engine_changed(OcrEngine::Windows);
        service.engine_changed(OcrEngine::Paddle);
        service.shutdown();
    }
}
