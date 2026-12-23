# 0001. Rust con Slint para la app

Fecha: 2026-12-19 · Estado: aceptada

## Contexto

Los traductores de escritorio existentes para Windows suelen ser pesados: mucha memoria en reposo y arranque lento. nawisimi busca lo contrario: liviano, rápido al abrir y con integración profunda con Windows (texto seleccionado, OCR, voz, atajos globales).

## Decisión

- **Lenguaje:** Rust.
- **Interfaz:** Slint, que dibuja sus propios controles sin navegador embebido.
- **APIs de Windows:** windows-rs, la librería oficial de Microsoft para Rust.

## Consecuencias

- Menos memoria y arranque más rápido que una app con navegador embebido o con recolector de basura.
- Acceso directo a UI Automation, `Windows.Media.Ocr` y `SpeechSynthesizer` desde windows-rs.
- Mostrar Markdown y LaTeX en las respuestas de los LLM es limitado en Slint. En el MVP se muestra texto plano.
- Rust tiene una curva de aprendizaje alta.

## Descartado

- **Go:** sus opciones de interfaz son Fyne (no se ve nativo) o Wails (navegador embebido). Sus bindings para COM y WinRT son menos maduros.
- **Tauri:** la interfaz es HTML dentro de WebView2, que usa bastante más memoria. Queda como alternativa si el prototipo muestra que Slint no sirve para los popups o la captura de pantalla.
