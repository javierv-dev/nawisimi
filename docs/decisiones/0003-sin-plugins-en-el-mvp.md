# 0003. Sin sistema de plugins en el MVP

Fecha: 2026-12-19 · Estado: aceptada

## Contexto

Un sistema de plugins permite que terceros agreguen servicios sin pasar por el proyecto. Pero casi todos los servicios de traducción son una petición HTTP con JSON, y uno compatible con la API de OpenAI cubre muchos LLM (DeepSeek, Gemini, OpenRouter, Ollama y otros).

## Decisión

- Los servicios se compilan dentro de la app, cada uno implementando un trait del núcleo.
- Cada servicio declara su configuración como datos (`SettingsSchema`) y la app arma el formulario.
- Los servicios no oficiales (Google web, Microsoft Edge, Edge TTS) van en un crate aparte, detrás de la feature `unofficial`.

## Consecuencias

- Menos código: no hace falta empaquetar plugins, mantener un SDK ni sostener un contrato estable con terceros.
- Arreglar un servicio roto exige publicar una versión nueva de la app. Con actualizaciones automáticas, el costo para el usuario es casi el mismo que actualizar un plugin.
- Solo el proyecto puede agregar servicios.

## Descartado

- **Plugins WASM con Extism, desde el MVP:** costaría unas 3 a 6 semanas, entre streaming, empaquetado y SDK. Se reconsidera si llegan pedidos de servicios que el proyecto no quiera mantener. Un adaptador WASM podría implementar los mismos traits sin cambiar el resto.
