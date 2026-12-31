# Política de privacidad de nawisimi

Vigente desde el 30 de diciembre de 2026. [English version](#privacy-policy-english)

nawisimi no tiene servidores propios, cuentas, publicidad ni telemetría. Quien lo desarrolla no recibe tus textos, tus capturas ni tus claves.

## Qué se guarda en tu computadora

| Dato | Dónde | Cómo borrarlo |
| --- | --- | --- |
| Configuración | `%APPDATA%\nawisimi\config.toml` | Borrar el archivo |
| Historial: textos originales, traducciones y errores (hasta 2000 entradas, más las favoritas) | `%APPDATA%\nawisimi\history.sqlite3`, sin cifrar | Desde la ventana Historial |
| Claves de API | Administrador de credenciales de Windows | Desde la página del servicio en Configuración, o en el propio Administrador |
| Registros de funcionamiento, sin tus textos ni tus claves (7 días) | `%LOCALAPPDATA%\nawisimi-data\logs` | Borrar la carpeta |

En la edición de Microsoft Store, Windows puede guardar estos archivos en la carpeta privada del paquete. En ese caso se borran al desinstalar.

## Qué se envía y a quién

- **Traducción:** el texto que pides traducir (escrito, seleccionado, del portapapeles o reconocido en una captura) se envía a cada servicio que tengas activo, junto con los idiomas y tu clave de API si el servicio la usa.
  - **DeepL:** [política de privacidad](https://www.deepl.com/privacy).
  - **Servicio compatible con OpenAI:** el servidor de la cuenta que tengas en uso (OpenRouter, Groq, Google Gemini, OpenAI u otro que configures). Rige la política de quien lo administra; algunos planes gratuitos permiten usar los textos para mejorar el servicio. Puede ser un programa en tu propia computadora. «Buscar modelos» le pide su lista de modelos con tu clave de API, sin enviar textos.
  - **Google Translate (web) y Microsoft Edge:** solo en la edición de GitHub. Políticas de [Google](https://policies.google.com/privacy) y [Microsoft](https://privacy.microsoft.com/privacystatement).
- **Lectura en voz alta:** con la voz de Windows, el texto no sale de la computadora. Con la voz de Edge, solo en la edición de GitHub, se envía a Microsoft.
- **Capturas de pantalla:** el texto se reconoce en tu computadora. La imagen no se guarda ni se envía.
- **Actualizaciones:** la edición de GitHub consulta GitHub al abrirse, salvo que lo desactives en Configuración › General. La de la Store se actualiza con Microsoft Store.

Cada servicio recibe también tu dirección IP, como en cualquier conexión a internet. Si configuras un proxy, las traducciones pasan por él.

## Tus controles

Eliges qué servicios están activos y puedes desactivarlos o quitar sus claves en cualquier momento. nawisimi solo lee la selección, el portapapeles o la pantalla cuando usas sus atajos o botones. Mientras está abierta, anota cuándo cambió el portapapeles, no su contenido.

## Contacto

Preguntas o reportes: [issues del repositorio](https://github.com/javierv-dev/nawisimi/issues). Son públicos: no incluyas datos personales.

---

## Privacy policy (English)

Effective December 30, 2026.

nawisimi has no servers of its own, accounts, ads or telemetry. Its developer does not receive your texts, screenshots or keys.

### What is stored on your computer

| Data | Where | How to delete it |
| --- | --- | --- |
| Settings | `%APPDATA%\nawisimi\config.toml` | Delete the file |
| History: source texts, translations and errors (up to 2000 entries, plus favorites) | `%APPDATA%\nawisimi\history.sqlite3`, unencrypted | From the History window |
| API keys | Windows Credential Manager | From the service page in Settings, or in Credential Manager itself |
| Diagnostic logs, without your texts or keys (7 days) | `%LOCALAPPDATA%\nawisimi-data\logs` | Delete the folder |

In the Microsoft Store edition, Windows may keep these files in the package's private folder. In that case they are deleted when you uninstall.

### What is sent and to whom

- **Translation:** the text you ask to translate (typed, selected, from the clipboard or recognized in a screenshot) is sent to each service you have enabled, together with the languages and your API key if the service uses one.
  - **DeepL:** [privacy policy](https://www.deepl.com/privacy).
  - **OpenAI-compatible service:** the server of the account in use (OpenRouter, Groq, Google Gemini, OpenAI or any other you configure). The policy of whoever runs it applies; some free plans allow your texts to be used to improve the service. It can be a program on your own computer. The model search asks it for its list of models with your API key, without sending any text.
  - **Google Translate (web) and Microsoft Edge:** GitHub edition only. Policies of [Google](https://policies.google.com/privacy) and [Microsoft](https://privacy.microsoft.com/privacystatement).
- **Reading aloud:** with the Windows voice, the text never leaves the computer. With the Edge voice, GitHub edition only, it is sent to Microsoft.
- **Screenshots:** text is recognized on your computer. The image is neither stored nor sent.
- **Updates:** the GitHub edition checks GitHub when it opens, unless you turn that off in Settings › General. The Store edition is updated by Microsoft Store.

Each service also receives your IP address, as with any internet connection. If you set up a proxy, translations go through it.

### Your controls

You choose which services are enabled and can disable them or remove their keys at any time. nawisimi only reads the selection, the clipboard or the screen when you use its shortcuts or buttons. While it is open, it notes when the clipboard changed, not its contents.

### Contact

Questions or reports: [repository issues](https://github.com/javierv-dev/nawisimi/issues). They are public: do not include personal data.
