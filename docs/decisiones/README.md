# Decisiones de arquitectura

Cada archivo registra una decisión importante: qué se decidió, por qué y qué se descartó. Una decisión no se edita después de aceptada; si cambia, se escribe una nueva que la reemplaza.

| N.º | Decisión | Estado |
| --- | --- | --- |
| [0001](0001-rust-y-slint.md) | Rust con Slint para la app | Aceptada |
| [0002](0002-puertos-y-adaptadores.md) | Arquitectura de puertos y adaptadores | Aceptada |
| [0003](0003-sin-plugins-en-el-mvp.md) | Sin sistema de plugins en el MVP | Aceptada |
| [0004](0004-licencia-de-slint.md) | Slint bajo su licencia Royalty-free | Aceptada |
| [0005](0005-resultado-del-prototipo.md) | Resultado del prototipo: Slint sirve y elecciones técnicas | Aceptada |
| [0006](0006-deteccion-de-idioma.md) | Detección de idioma con whichlang | Aceptada |
| [0007](0007-plantillas-de-prompt.md) | Plantillas de prompt en los proveedores compatibles con OpenAI | Aceptada |
| [0008](0008-traducciones-de-la-interfaz.md) | Traducciones de la interfaz: español como base y un `.po` compartido por Slint y Rust | Aceptada |
| [0009](0009-actualizaciones-con-velopack.md) | Actualizaciones con Velopack: aviso en la interfaz y aplicación al salir | Aceptada |
| [0010](0010-tamano-de-la-interfaz.md) | Tamaño de la interfaz: escala de Windows por monitor × un porcentaje elegido | Aceptada |
| [0011](0011-motor-paddleocr.md) | PaddleOCR como segundo motor de OCR, en un proceso aparte con el OCR de Windows como respaldo | Aceptada |
| [0012](0012-cambio-de-nombre.md) | El proyecto pasa a llamarse nawisimi | Aceptada |
| [0013](0013-arranque-con-windows.md) | Arranque con Windows mediante la clave `Run` del usuario | Aceptada |
| [0014](0014-fuente-y-tamano-del-texto.md) | Fuente para toda la app y tamaño solo para el texto que se lee | Aceptada |
| [0015](0015-edicion-microsoft-store.md) | Edición para Microsoft Store, instalable con Winget y sin servicios no oficiales | Aceptada |
| [0016](0016-cuentas-de-proveedores.md) | Cuentas de proveedores de IA con plantillas, una en uso a la vez | Aceptada |

Formato de cada archivo: **Contexto** (el problema), **Decisión**, **Consecuencias** (qué se gana y qué se paga) y **Descartado** (alternativas y por qué no).
