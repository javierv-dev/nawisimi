# 0005. Resultado del prototipo: Slint sirve y elecciones técnicas

Fecha: 2026-12-19 · Estado: aceptada

## Contexto

La decisión 0001 eligió Slint, pero dejó a Tauri como alternativa si el prototipo mostraba que Slint no servía para los popups o la captura de pantalla. `arquitectura.md` además dejaba cuatro preguntas abiertas: atajos globales, capa de captura, audio y popup sin robar el foco. El prototipo (pruebas 1 a 6) se hizo en los crates definitivos para responderlas con código y mediciones.

## Decisión

- **Slint se queda; Tauri se descarta.** La ventana se abre junto al cursor sin quitarle el foco a la app de origen: Slint la crea con `with_active(false)` y `nawisimi-platform-windows` la muestra con `SW_SHOWNOACTIVATE` y `WS_EX_NOACTIVATE`. La capa de captura va a 60 cuadros por segundo. El ícono de bandeja usa `SystemTrayIcon` de Slint, sin crates extra. Después de ver las demos y apps hechas con Slint, el usuario aprobó también el aspecto visual que se puede lograr.
- **Renderizador por software por defecto.** Arranca en 47 ms y usa 22 MB, contra 280 ms y 140 MB del de OpenGL (femtovg), con el mismo resultado visual. `NAWISIMI_RENDERER` permite cambiarlo.
- **Atajos globales:** `RegisterHotKey` con windows-rs en un hilo propio con su `GetMessageW`, y aviso a la interfaz con `slint::invoke_from_event_loop`. Sin ventana, `WM_HOTKEY` llega como mensaje de hilo y el event loop de winit lo descarta. Medido: 12,5 ms del atajo a la ventana visible.
- **Texto seleccionado:** primero UI Automation (`TextPattern`) y, si no da texto, Ctrl+C restaurando todo el portapapeles. A las terminales nunca se les envía Ctrl+C, porque interrumpe el programa que corre ahí.
- **Capa de captura:** ventana de Slint sin marco con la foto congelada de la pantalla (GDI `BitBlt`), y no una ventana Win32 propia. Antes del OCR la región se amplía al doble, porque `Windows.Media.Ocr` confunde menos letras en el texto de interfaz.
- **Traducción:** el proveedor solo envía fragmentos (`Delta`) y devuelve el texto final. `Started`, `Done` y `Failed` los emite el orquestador, así ningún proveedor puede olvidarlos. El proveedor no recibe un `CancellationToken`: el orquestador cancela descartando su future, lo que corta la conexión HTTP. Los eventos llevan la petición y el proveedor, y la interfaz descarta los de peticiones viejas.
- **Audio:** `MediaPlayer` de WinRT, y no `rodio`. No suma dependencias y decodifica WAV (voz de Windows) y MP3 (Edge TTS). Medido: ~165 ms hasta que suena; ~550 ms la primera vez, por crear el reproductor.

## Consecuencias

- La fase 2 parte de este código; H5 lo pasa a calidad de producción.
- El boceto de contratos de `arquitectura.md` se actualiza con la forma de `TranslateProvider` y `TranslateEvent`.
- Siguen sin probarse con Slint: el menú de la bandeja, el formulario generado desde `SettingsSchema`, las traducciones con `@tr` y mostrar Markdown (ya se sabía que es limitado).
- Limitaciones conocidas: en las terminales no se lee la selección; el OCR confunde algunos caracteres ("2026" sale "2826"); la voz de Windows suena robótica.
- En debug, las dependencias se compilan optimizadas (`opt-level = 2`); sin eso la capa de captura iba a 20 cuadros por segundo. La CI las compila sin optimizar.

## Descartado

- **Tauri:** ya no hace falta la alternativa de la 0001.
- **Crate `global-hotkey`:** hace lo mismo que `RegisterHotKey`, pero suma una ventana oculta y un canal.
- **Ventana Win32 propia para la captura:** la de Slint alcanzó 60 cuadros por segundo y comparte el estilo del resto.
- **`rodio`:** sumaría cpal y symphonia sin una ventaja medible.
- **Femtovg (OpenGL) por defecto:** tarda más en arrancar y usa más memoria, sin diferencia visual.
