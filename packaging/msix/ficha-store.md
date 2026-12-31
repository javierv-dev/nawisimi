# Ficha de nawisimi en Microsoft Store

Textos para Partner Center. La dependencia de una clave de API va al inicio de la descripción (política 10.2.4) y el uso de IA generativa se declara (política 11.16).

## Datos generales

| Campo | Valor |
| --- | --- |
| Precio | Gratis |
| Categoría | Productividad |
| Política de privacidad | https://github.com/javierv-dev/nawisimi/blob/main/docs/privacidad.md |
| Sitio web | https://github.com/javierv-dev/nawisimi |
| Soporte | https://github.com/javierv-dev/nawisimi/issues |
| Transmite datos personales | Sí: el texto que el usuario pide traducir |
| Usa IA generativa en vivo | Sí, con servicios compatibles con OpenAI |

## Español

**Descripción**

> Para traducir necesitas una clave de API propia: de DeepL o de un servicio compatible con OpenAI. También puedes usar un modelo en tu computadora, por ejemplo con Ollama. El reconocimiento de texto y la lectura en voz alta funcionan sin clave.
>
> nawisimi traduce sin salir de lo que estás haciendo. Selecciona un texto en cualquier programa, pulsa un atajo y la traducción aparece junto al cursor.
>
> • Traduce el texto seleccionado, el que escribas o el de una zona de la pantalla.
> • Compara varios servicios de traducción a la vez.
> • Reconoce texto en imágenes sin enviarlas a internet, con el OCR de Windows o con PaddleOCR.
> • Lee en voz alta con las voces de Windows.
> • Guarda un historial en tu computadora, con búsqueda y favoritos.
> • Sin cuentas, publicidad ni telemetría. Tus claves se guardan en el Administrador de credenciales de Windows.
>
> Los servicios compatibles con OpenAI generan las traducciones con inteligencia artificial y pueden equivocarse. Desde «Acerca de» puedes informar de contenido inadecuado.
>
> nawisimi es software libre, con licencia MIT. El reconocimiento y la lectura usan los idiomas y las voces instalados en Windows; PaddleOCR solo reconoce alfabeto latino y necesita un procesador con AVX2.

**Descripción corta:** Traduce el texto seleccionado o el de la pantalla con un atajo. Necesita tu clave de API de DeepL o de un servicio compatible con OpenAI.

**Palabras clave:** OCR, texto en pantalla, app para traducir

## English

**Description**

> To translate, you need your own API key: from DeepL or from an OpenAI-compatible service. You can also use a model on your computer, for example with Ollama. Text recognition and reading aloud work without a key.
>
> nawisimi translates without leaving what you are doing. Select text in any program, press a shortcut and the translation appears next to the cursor.
>
> • Translate selected text, text you type, or text from an area of the screen.
> • Compare several translation services at once.
> • Recognize text in images without sending them online, with Windows OCR or PaddleOCR.
> • Read text aloud with Windows voices.
> • Keep a history on your computer, with search and favorites.
> • No accounts, ads or telemetry. Your keys are stored in Windows Credential Manager.
>
> OpenAI-compatible services generate translations with artificial intelligence and can make mistakes. You can report inappropriate content from the About window.
>
> nawisimi is free software under the MIT license. Recognition and reading aloud use the languages and voices installed in Windows; PaddleOCR only recognizes the Latin alphabet and needs a processor with AVX2.

**Short description:** Translate selected or on-screen text with a shortcut. Requires your own API key for DeepL or an OpenAI-compatible service.

**Keywords:** OCR, screen text, read aloud, language app

## Capturas

PNG, tomadas con la edición de la Store y sin datos personales. Al menos las tres primeras:

1. Ventana principal con una traducción terminada.
2. Texto seleccionado en otro programa, con la ventana de nawisimi al lado.
3. Selección de una zona de la pantalla para el OCR.
4. Configuración › Servicios.
5. Historial.

## Justificación de runFullTrust (en inglés)

> nawisimi is a Win32 desktop app written in Rust. It needs full trust to register global keyboard shortcuts, read the text selected in other apps through UI Automation (or by simulating Ctrl+C) when the user presses a shortcut, capture the screen area the user selects for OCR, and run its bundled OCR engine (nawisimi-ocr.exe) as a child process. It does not require administrator rights.

## Notas para la certificación (en inglés)

Van en Additional Testing Information. Las claves se escriben solo ahí, en Credentials (`DeepL API key`, `AI Base URL`, `AI Model`, `AI API key`), nunca en las notas ni en este archivo.

> nawisimi opens in the notification area (system tray). Click its icon or press Alt+T to open the window.
>
> To test translation with DeepL:
> 1. Right-click the tray icon > Settings > Services > DeepL.
> 2. Paste the DeepL API key from the Credentials section, enable the service and save.
> 3. Press Alt+T, type a sentence and press Enter.
>
> To test the generative AI service:
> 1. Settings > Services > OpenAI-compatible.
> 2. Choose the Custom template (if accounts are already listed, click Add account first). Enter AI Base URL, AI Model and AI API key from the Credentials section, save and enable the service.
> 3. Translate a sentence as above. To report inappropriate AI content: right-click the tray icon > About > Report a problem or inappropriate content.
>
> Shortcuts: Alt+Shift+T translates the selected text. Alt+Shift+O recognizes and translates a screen area.
>
> Text recognition and reading aloud use the OCR languages and voices installed in Windows. No account is needed.
