# Arquitectura de nawisimi

Estado: base técnica del MVP, 2026-12-19, actualizada con el resultado del prototipo (decisión 0005) y con el motor PaddleOCR (decisión 0011). Se ajusta durante el desarrollo.

## Estilo: puertos y adaptadores

El núcleo (`nawisimi-core`) define los tipos del dominio y los contratos (traits) que necesita: traducir, reconocer texto, sintetizar voz, reproducir audio. No conoce Windows, ni la interfaz, ni HTTP, ni SQLite.

Todo lo demás son adaptadores que implementan esos contratos:

- los proveedores HTTP (`nawisimi-providers`, `nawisimi-providers-unofficial`);
- la plataforma (`nawisimi-platform-windows`);
- el almacenamiento (`nawisimi-storage`);
- PaddleOCR, que corre en un proceso aparte (`nawisimi-ocr-paddle`; ver «Motor PaddleOCR»).

El binario (`nawisimi`) es la raíz de composición: crea los adaptadores, los conecta con el núcleo y dibuja la interfaz.

### Regla de dependencias

Las dependencias siempre apuntan hacia el núcleo. Ningún adaptador depende de otro.

```
                                    nawisimi (binario)
         ┌──────────────────┬──────────────┴───┬──────────────────┬──────────────────┐
         ▼                  ▼                  ▼                  ▼                  ▼
nawisimi-providers  nawisimi-providers  nawisimi-platform   nawisimi-storage   nawisimi-ocr
                      -unofficial          -windows                              -paddle
         │                  │                  │                  │                  │
         └──────────────────┴──────────────┬───┴──────────────────┴──────────────────┘
                                           ▼
                                     nawisimi-core
```

`nawisimi-ocr-paddle` también depende de `nawisimi-ocr-protocol` (sin dependencias: los mensajes y las constantes que comparte con el proceso del motor). El proceso del motor (`engines/nawisimi-ocr`) depende de ese mismo crate y de `oar-ocr`, no de `nawisimi-core`.

`nawisimi-providers-unofficial` se incluye en el binario con la feature `unofficial`, activa por defecto. Compilar con `--no-default-features` produce una edición sin servicios no oficiales: la de Microsoft Store (decisión 0015).

## Crates

| Crate | Responsabilidad | Dependencias externas principales |
| --- | --- | --- |
| `nawisimi-core` | Tipos del dominio, contratos de proveedores, esquema de configuración y orquestador que consulta a los proveedores en paralelo | tokio (sync), tokio-util (cancelación), serde, thiserror, async-trait, whichlang (detección de idioma) |
| `nawisimi-providers` | Proveedores oficiales: DeepL y uno compatible con OpenAI (con streaming SSE) | reqwest (rustls, stream), serde_json |
| `nawisimi-providers-unofficial` | Proveedores no oficiales: Google web, Microsoft Edge, Edge TTS. Su protocolo cambia sin aviso: cada módulo dice de dónde sale y tiene una prueba `#[ignore]` contra el servicio real | reqwest, tokio-tungstenite (WebSocket de Edge TTS), uuid |
| `nawisimi-platform-windows` | Atajos globales, texto seleccionado, captura de pantalla, portapapeles (y escucha de sus cambios), instancia única, OCR y voz de Windows, reproducción de audio, idioma de la interfaz de Windows | windows (windows-rs), tokio (`spawn_blocking`) |
| `nawisimi-ocr-protocol` | Mensajes binarios entre nawisimi y el motor PaddleOCR (stdin y stdout), tamaños máximos y nombres de los modelos. Sin dependencias | ninguna |
| `nawisimi-ocr-paddle` | Adaptador `PaddleOcr: OcrProvider`: busca el motor, lo lanza, lo reutiliza, lo cierra, lo mete en un Job Object | nawisimi-ocr-protocol, windows (Job Object), tokio (`spawn_blocking`) |
| `nawisimi-storage` | Configuración en TOML, API keys en el Administrador de credenciales, historial en SQLite | toml, serde, rusqlite, keyring, directories, tempfile (guardado atómico) |
| `nawisimi` | Interfaz en Slint, ventanas, bandeja, raíz de composición, actualizaciones, logging, traducción de la interfaz | slint, slint-build, tokio (runtime), velopack, tracing, anyhow |
| `engines/nawisimi-ocr` | El motor PaddleOCR: un ejecutable aparte, **fuera del workspace** de Cargo, con CRT dinámica y su propio `Cargo.lock` (decisión 0011) | oar-ocr, ort (ONNX Runtime), image |

## Estructura de carpetas

```
nawisimi/
├── Cargo.toml                       # workspace, versiones y lints compartidos
├── rust-toolchain.toml              # versión de Rust con rustfmt y clippy
├── LICENSE
├── README.md
├── engines/
│   └── nawisimi-ocr/                # motor PaddleOCR (fuera del workspace; CRT dinámica)
│       ├── Cargo.toml, Cargo.lock, build.rs
│       ├── .cargo/config.toml       # solo manda la salida a target\ocr-engine (no puede quitar crt-static)
│       ├── run-cargo.ps1            # cargo con RUSTFLAGS de CRT dinámica
│       ├── install-engine.ps1       # copia motor, modelos, avisos y DLL de la CRT junto a nawisimi.exe
│       ├── models.sha256            # SHA-256 de los tres archivos de modelos
│       ├── THIRD-PARTY-NOTICES.md   # licencias de oar-ocr, los modelos, ONNX Runtime y la CRT
│       └── src/                     # main.rs (bucle del proceso), recognizer.rs, layout.rs, image_prep.rs
├── packaging/
│   └── msix/                        # manifiesto, íconos y pack.ps1 del paquete de Microsoft Store (decisión 0015)
├── docs/
│   ├── arquitectura.md              # este archivo
│   ├── nomenclatura.md              # nombres, idioma y escritura
│   ├── privacidad.md                # política de privacidad; «Acerca de» la enlaza: no mover
│   └── decisiones/                  # un archivo por decisión importante
└── crates/
    ├── nawisimi/                    # binario
    │   ├── Cargo.toml
    │   ├── build.rs                 # compila ui/*.slint con slint-build, incrusta lang/ y el ícono del .exe
    │   ├── assets/                  # nawisimi.ico (exe, instalador) y nawisimi.png; ver su README
    │   ├── lang/
    │   │   └── en/LC_MESSAGES/nawisimi.po  # traducción al inglés (decisión 0008)
    │   ├── ui/
    │   │   ├── main-window.slint    # entrada de texto y resultados por servicio
    │   │   ├── capture-overlay.slint
    │   │   ├── settings-window.slint
    │   │   ├── about-window.slint   # incluye AboutSlint (decisión 0004)
    │   │   └── components/          # piezas reutilizables (tarjeta de resultado, formulario por esquema)
    │   └── src/
    │       ├── main.rs              # Velopack, logging, runtime de tokio, arranque
    │       ├── app.rs               # raíz de composición: crea y conecta todo
    │       ├── registry.rs          # lista de proveedores compilados
    │       ├── ocr.rs               # motor de OCR elegido (Windows o PaddleOCR) y su respaldo
    │       ├── i18n.rs              # idioma de la interfaz y traducción de los textos de Rust
    │       ├── updates.rs           # actualizaciones con Velopack (decisión 0009)
    │       ├── tray.rs
    │       └── views/               # controladores de cada ventana
    │           ├── main_window.rs
    │           ├── capture.rs
    │           ├── settings.rs
    │           ├── settings/accounts.rs  # cuentas de un servicio (decisión 0016)
    │           ├── scale.rs         # tamaño de la interfaz: escala de Windows × porcentaje (decisión 0010)
    │           └── about.rs
    ├── nawisimi-core/
    │   └── src/
    │       ├── lib.rs
    │       ├── lang.rs              # idiomas
    │       ├── detect.rs            # detección local del idioma
    │       ├── translate.rs         # TranslateProvider, TranslateRequest, TranslateEvent
    │       ├── ocr.rs               # OcrProvider, OcrResult con cajas de texto
    │       ├── tts.rs               # TtsProvider, AudioOutput
    │       ├── settings_schema.rs   # campos declarados por cada proveedor
    │       ├── orchestrator.rs      # consultas en paralelo y cancelación
    │       └── error.rs
    ├── nawisimi-providers/
    │   └── src/
    │       ├── lib.rs
    │       ├── http.rs              # cliente compartido, proxy, redacción de secretos en logs
    │       ├── deepl.rs
    │       ├── openai_compat.rs
    │       └── openai_templates.rs  # URL, modelo y parámetros recomendados por proveedor
    ├── nawisimi-providers-unofficial/
    │   └── src/
    │       ├── lib.rs
    │       ├── google_web.rs
    │       ├── microsoft_edge.rs
    │       └── edge_tts.rs
    ├── nawisimi-platform-windows/
    │   └── src/
    │       ├── lib.rs
    │       ├── hotkeys.rs
    │       ├── selection.rs         # UI Automation, con Ctrl+C como respaldo
    │       ├── capture.rs
    │       ├── clipboard.rs
    │       ├── autostart.rs         # arranque con Windows (decisiones 0013 y 0015)
    │       ├── package.rs           # ¿corre desde un paquete MSIX?
    │       ├── locale.rs            # idioma de la interfaz de Windows
    │       ├── shell_icons.rs       # refresca los íconos del Explorador tras actualizar
    │       ├── single_instance.rs
    │       ├── ocr.rs               # Windows.Media.Ocr como OcrProvider
    │       ├── speech.rs            # SpeechSynthesizer como TtsProvider
    │       └── audio.rs             # AudioOutput
    ├── nawisimi-ocr-protocol/
    │   └── src/lib.rs               # mensajes, codificación y constantes compartidas
    ├── nawisimi-ocr-paddle/
    │   ├── src/
    │   │   ├── lib.rs               # PaddleOcr: OcrProvider, ciclo de vida del proceso
    │   │   ├── files.rs             # dónde están nawisimi-ocr.exe y models\
    │   │   ├── host.rs              # AVX2 y DirectML.dll del equipo
    │   │   ├── session.rs           # lanzar, saludo, pedido con tiempo límite, cierre
    │   │   ├── error_mode.rs        # el hijo no abre cuadros de error de Windows
    │   │   ├── job.rs               # Job Object (KILL_ON_JOB_CLOSE)
    │   │   └── bin/fake_engine.rs   # motor de mentira para las pruebas
    │   └── tests/                   # ciclo de vida con el motor falso; prueba ignorada con el real
    └── nawisimi-storage/
        └── src/
            ├── lib.rs
            ├── config.rs            # config.toml
            ├── accounts.rs          # cuentas de un servicio y cuál está en uso
            ├── secrets.rs           # API keys en el Administrador de credenciales
            ├── history.rs
            └── migrations.rs        # esquema versionado con PRAGMA user_version
```

Tras el prototipo existen `nawisimi`, `nawisimi-core`, `nawisimi-providers` y `nawisimi-platform-windows`, con parte de los módulos de arriba (más `popup.rs`, que muestra la ventana sin robar el foco). El resto se crea en el MVP.

## Contratos del núcleo

Resumen de `crates/nawisimi-core` (H1); el código es la referencia.

```rust
#[async_trait::async_trait]
pub trait TranslateProvider: Send + Sync {
    fn id(&self) -> &'static str;
    fn display_name(&self) -> &str;
    /// El orquestador no le pide destinos que no admite; un origen no admitido le llega como None.
    fn supports(&self, lang: Lang) -> bool { true }

    /// Devuelve el texto completo. Con streaming, también envía cada fragmento por `deltas`.
    /// No recibe token de cancelación: el orquestador cancela descartando el future.
    async fn translate(&self, request: &TranslateRequest, deltas: &DeltaSink) -> Result<String, ProviderError>;
}

pub struct TranslateRequest {
    pub text: String,
    pub source: Option<Lang>,    // elegido o detectado; None deja que el servicio lo deduzca
    pub target: Lang,
    pub alternate: Option<Lang>, // destino si el texto ya está en `target`
}

/// Lo emite el orquestador, no el proveedor, y llega dentro de
/// `Update { request: RequestId, provider: &'static str, event }`.
pub enum TranslateEvent {
    Started,
    Delta(String), // fragmento de texto, para proveedores con streaming
    Done { text: String },
    Failed(ProviderError),
}

#[async_trait::async_trait]
pub trait OcrProvider: Send + Sync {
    fn id(&self) -> &'static str;
    fn display_name(&self) -> &str;
    fn returns_boxes(&self) -> bool; // necesario para traducir imágenes en la versión 2.0
    fn available_langs(&self) -> Vec<Lang>; // con el OCR de Windows, los paquetes instalados
    async fn recognize(&self, image: &OcrImage, lang: Option<Lang>) -> Result<OcrResult, ProviderError>;
}

#[async_trait::async_trait]
pub trait TtsProvider: Send + Sync {
    fn id(&self) -> &'static str;
    fn display_name(&self) -> &str;
    fn supports(&self, lang: Lang) -> bool { true }
    /// Devuelve audio; reproducirlo es trabajo de AudioOutput, no del proveedor.
    async fn synthesize(&self, text: &str, lang: Option<Lang>) -> Result<Audio, ProviderError>;
}

pub trait AudioOutput: Send + Sync {
    fn play(&self, audio: &Audio) -> Result<(), ProviderError>; // corta lo que estuviera sonando
    fn stop(&self);
    fn is_playing(&self) -> bool;
}

/// Lo que la app sabe de un proveedor sin crearlo: arma el formulario con el esquema aunque el
/// proveedor todavía no tenga sus datos, y lo crea con `build`. `P` es el trait (`dyn TranslateProvider`…).
pub struct ProviderDescriptor<P: ?Sized> {
    pub id: &'static str, // kebab-case y estable: clave en el config.toml y en las credenciales
    pub display_name: &'static str,
    pub settings_schema: fn() -> SettingsSchema,
    pub build: fn(&SettingsValues) -> Result<Arc<P>, ProviderError>,
}
```

`ProviderError` distingue, además de los errores de red y de API, `UnsupportedLang(Lang)`, `NotInstalled { component, lang }` (falta un paquete de OCR o una voz de Windows; el mensaje dice dónde instalarlo) e `ImageTooLarge { max }`. Los `Debug` de `TranslateRequest`, `TranslateEvent`, `OcrLine` y `SettingValue` ocultan el texto.

`Lang` es un enum con los 20 idiomas de la app; se guarda en el TOML como su etiqueta BCP-47 (`"es"`, `"zh-Hant"`). `detect::detect(text)` lo deduce sin conexión (decisión 0006).

Se usa `async-trait` porque los proveedores se guardan como `Box<dyn TranslateProvider>`, y un `async fn` nativo en un trait no se puede usar a través de `dyn`.

### Configuración declarada como datos

Cada proveedor describe sus campos y la interfaz arma el formulario. Ningún proveedor dibuja su propia ventana.

```rust
pub struct SettingsSchema {
    pub fields: Vec<SettingsField>,
}

pub struct SettingsField {
    pub key: &'static str,
    pub label: &'static str,   // en inglés; la interfaz la traduce
    pub kind: FieldKind,
    pub required: bool,
}

pub enum FieldKind {
    Text { default: Option<String> },
    Secret,                    // se guarda en el Administrador de credenciales, nunca en el TOML
    Url { default: Option<String> },
    Select { options: Vec<String>, default: usize },
    Number { min: f64, max: f64, default: f64 },
    Toggle { default: bool },
}
```

Los valores llegan al proveedor como `SettingsValues` (clave → `SettingValue`), ya juntados del `config.toml` y del Administrador de credenciales, con los valores por defecto del esquema aplicados. Su `Debug` oculta los textos, que pueden ser API keys.

### Cuentas de un servicio

El servicio compatible con OpenAI (`registry::ACCOUNTS_SERVICE`) guarda varias cuentas y usa una a la vez; motivos en la [decisión 0016](decisiones/0016-cuentas-de-proveedores.md).

- **Dos ids:** el del servicio (`openai-compat`) no cambia y es el del historial, el orden y las tarjetas. El de la cuenta (`openai-compat`, `openai-compat-2`…) es donde se guardan sus valores y su clave. `AppConfig::storage_id` da el de la cuenta en uso.
- **Lista:** `[provider_accounts.openai-compat]` en `config.toml`, con `active` y las cuentas (`id`, `name`, `template`). La maneja `nawisimi-storage::accounts`.
- **Al arrancar,** `recover_accounts` agrega a la lista las secciones de `provider_settings` sin cuenta: la configuración única de antes, o las que quedaron tras usar una versión anterior.
- **Plantillas:** `nawisimi-providers::openai_templates`. Se copian al crear la cuenta.
- **«Buscar modelos»:** `openai_compat::list_models` (`GET /models`). Configuración solo usa la clave guardada si la URL escrita es del mismo servidor con el que se guardó.
- **Cambiar de cuenta:** en Configuración (`views/settings/accounts.rs`) o en el menú ⋯ de la tarjeta, que repite la traducción solo con ese servicio.

## Flujo: traducir el texto seleccionado

1. `nawisimi-platform-windows` detecta el atajo y envía un evento a la app.
2. La app pide el texto seleccionado: primero por UI Automation y, si falla, simulando Ctrl+C y restaurando el portapapeles. En una terminal no se envía Ctrl+C (interrumpiría el programa) y las apps de terminal dibujan su propia selección, que UI Automation no ve. Allí se usa el texto del portapapeles si cambió en los últimos 30 s (las apps de terminal copian al seleccionar y lo avisan); la ventana indica hace cuántos segundos se copió. Un escucha de cambios del portapapeles (`clipboard_watch`, hilo propio con una ventana solo de mensajes) guarda el instante del último cambio, nunca el contenido. Lo que nawisimi misma escribe en el portapapeles (restaurarlo, copiar) no cuenta como reciente.
3. La app muestra la ventana principal junto al cursor y arma un `TranslateRequest`.
4. El orquestador lanza cada proveedor activo en su propia tarea de tokio, todas con el mismo `CancellationToken`.
5. El orquestador emite un `TranslateEvent` por proveedor al empezar y al terminar; los proveedores con streaming suman un `Delta` por cada fragmento que llega.
6. La app recibe los eventos y actualiza la tarjeta de cada servicio con `Weak::upgrade_in_event_loop` de Slint.
7. Cuando todos terminan, `nawisimi-storage` guarda la entrada en el historial.

Una petición nueva cancela la anterior antes de empezar.

El OCR sigue el mismo camino: el atajo abre `capture-overlay`, el usuario elige la región y la imagen pasa por un `OcrProvider` antes de llegar al orquestador como texto. Hay dos `OcrProvider`: el OCR de Windows (por defecto y respaldo) y PaddleOCR (opcional, `ocr_engine` en `config.toml`). El OCR de Windows solo reconoce los idiomas cuyo paquete está instalado en Windows; si falta, la app avisa qué paquete instalar. Con PaddleOCR elegido, cualquier falla repite la captura con el OCR de Windows y la ventana lo avisa (`crates/nawisimi/src/ocr.rs`).

## Modelo de hilos

- **Hilo principal:** el event loop de Slint (ventanas y bandeja). Nada bloqueante corre aquí.
- **Runtime de tokio multihilo:** se crea en `main.rs` y corre en sus propios hilos. Atiende la red, los proveedores y el historial. rusqlite es síncrono, así que sus llamadas van por `spawn_blocking`.
- **De tokio a la interfaz:** `slint::invoke_from_event_loop` o `Weak::upgrade_in_event_loop`.
- **De la interfaz a tokio:** un `tokio::runtime::Handle` guardado en la app, con `handle.spawn(...)`.
- **APIs async de WinRT** (OCR y voz de Windows): se esperan dentro de `spawn_blocking`, para no bloquear ni el hilo de Slint ni los de tokio.

## Proxy

Hay un solo proxy, global: `AppConfig.proxy`. La app lo pasa a cada proveedor de traducción (oficiales y no oficiales) como el valor `proxy_url` de sus `SettingsValues` antes de `build`; no es un campo de ningún esquema, así que nunca se guarda por proveedor ni aparece en la ventana de configuración. Admite `http://`, `https://` y `socks5://` (feature `socks` de reqwest). Las conexiones a `localhost` no pasan por el proxy (Ollama, LM Studio). El usuario y la clave del proxy no van en el `config.toml`: la clave irá en el Administrador de credenciales (proveedor `proxy`, clave `password`). El WebSocket de Edge TTS todavía no usa el proxy.

## Idioma de la interfaz

El español es el idioma base y el inglés una traducción; el detalle y los motivos están en la [decisión 0008](decisiones/0008-traducciones-de-la-interfaz.md).

- **Textos de Slint:** `@tr("frase en español")`. `build.rs` incrusta `lang/*/LC_MESSAGES/nawisimi.po` en el ejecutable, sin contexto por defecto.
- **Textos de Rust:** `i18n::tr` y `i18n::tr_args` (con `{}`) buscan la misma frase en ese `.po`, incrustado con `include_str!`. Si no hay traducción, o el idioma es el español, devuelven la frase tal cual. Los mensajes de los logs no se traducen.
- **Elección:** `ui_lang` en `config.toml` vale `system` (por defecto), `es` o `en`. Con `system`, español si el idioma de la interfaz de Windows es español (`nawisimi-platform-windows::locale`) y, si no, inglés.
- **Arranque y cambios:** `main.rs` llama a `i18n::apply` justo después de crear la primera ventana (Slint no acepta el idioma antes). Al guardar Configuración › General se vuelve a llamar y las vistas abiertas reescriben sus textos de Rust (`views::language_changed`).
- **Nombres de idiomas:** en inglés salen de `Lang::english_name` (con «Chinese (Simplified)» y «Chinese (Traditional)» para que la lista siga en orden alfabético); el orden de los selectores cambia con el idioma de la interfaz.
- **Etiquetas de los proveedores:** el esquema las declara en inglés; con la interfaz en español se traducen con una tabla de `views/settings.rs` y en inglés se muestran tal cual.
- **Mensajes de los proveedores:** los crates de proveedores escriben sus errores en español; la interfaz los busca en el `.po` (sección «Mensajes de los proveedores y del sistema»). Los que llevan un dato en medio (`el servicio no devolvió JSON válido (línea {}, columna {})`) se reconocen por plantilla (`PROVIDER_TEMPLATES` en `i18n.rs`) y conservan el dato. Lo que escribe el servicio o el sistema se muestra sin traducir.
- **Control:** una prueba (`i18n/tests.rs`) revisa que cada `@tr` y cada `tr("…")` tenga traducción y que el `.po` no tenga frases sobrantes.

## Tamaño de la interfaz

`ui_scale` en `config.toml` (100, 115 por defecto, 125 o 150) agranda texto, controles y ventanas a la vez: cada ventana usa la escala de Windows de su monitor por ese porcentaje, menos la capa del OCR. La lógica está en `views/scale.rs` y `views/mod.rs`; el mecanismo, la evidencia del código de Slint y las limitaciones, en la [decisión 0010](decisiones/0010-tamano-de-la-interfaz.md).

## Fuente y tamaño del texto

`font_family` en `config.toml` cambia la fuente de todas las ventanas (sin la clave, `Segoe UI Variable Text`) y `text_size` (12 a 24 px, 13 por defecto) solo el tamaño del texto original y de las traducciones. Rust los pasa a `Theme.custom-font` y `Theme.reading-size` en `views::apply_content_theme`; la lista de fuentes sale de `nawisimi-platform-windows::fonts`. Motivos y límites, en la [decisión 0014](decisiones/0014-fuente-y-tamano-del-texto.md).

## Motor PaddleOCR

PaddleOCR (PP-OCRv5 mobile, `oar-ocr` sobre ONNX Runtime) reconoce mejor que el OCR de Windows, pero reserva 250–460 MB que ONNX Runtime no devuelve y exige AVX2 y la CRT dinámica. Por eso vive en un proceso aparte, `nawisimi-ocr.exe`; el detalle y los motivos están en la [decisión 0011](decisiones/0011-motor-paddleocr.md).

- **Protocolo:** binario por stdin y stdout (`[tipo][largo][contenido]`): nawisimi envía la imagen BGRA con su ancho y alto, el motor responde con líneas (texto y caja) o con un error tipado (sin AVX2, modelo faltante, fallo de ONNX, pedido inválido). Los mensajes y su codificación están en `nawisimi-ocr-protocol`.
- **Ciclo de vida:** el adaptador lanza el motor con el primer pedido, lo reutiliza y espera su saludo (hasta 15 s) con la versión del protocolo. El motor **termina solo a los 30 s sin pedidos** (`ENGINE_IDLE_TIMEOUT`) y cuando nawisimi cierra su stdin; así toda su memoria vuelve al sistema. El adaptador no reutiliza uno que lleva 27 s sin usarse: lo mata y lanza el nuevo después, nunca conviven dos. Un Job Object con `KILL_ON_JOB_CLOSE` lo mata si nawisimi muere; nawisimi lo cierra al salir (antes del actualizador) y al volver al OCR de Windows (si hay un pedido en curso, ese pedido lo cierra al terminar). Sin ventana de consola (`CREATE_NO_WINDOW`) ni cuadros de error de Windows (`SetErrorMode` solo al lanzarlo). Escribir el pedido y esperar la respuesta tienen un tiempo límite común de 60 s, y si pasa se mata al motor. Si el motor se cerró justo cuando llegaba un pedido, se lanza otro y se repite una vez. Tras 2 fallos de arranque seguidos no se reintenta durante 5 minutos.
- **Archivos:** `nawisimi-ocr.exe` y `models\` (3 archivos) junto a `nawisimi.exe` (en Velopack, `current\`), o en la carpeta de `NAWISIMI_OCR_DIR` para desarrollar. Se buscan en cada uso, igual que AVX2 y `DirectML.dll`: si algo falta, PaddleOCR no se lanza y Configuración lo avisa.
- **Configuración:** `ocr_engine` vale `windows-ocr` (por defecto) o `paddle-ocr`, los ids de los proveedores; `windows` y `paddle` se aceptan como alias.
- **Respaldo:** cualquier falla de PaddleOCR, o una respuesta sin texto, repite la captura con el OCR de Windows y la ventana lo avisa.
- **Compilación:** el motor está fuera del workspace y se compila con `engines/nawisimi-ocr/run-cargo.ps1` (fija `RUSTFLAGS` con CRT dinámica; el `.cargo/config.toml` de la raíz fija `crt-static` y una configuración propia no puede deshacerlo). `nawisimi.exe` sigue con `crt-static`.
- **Procesamiento:** el motor amplía la imagen hasta 2x y la reduce si pasa de 2,5 megapíxeles (una 4K se procesa a 0,55x; con 8,3 MP el motor pasaba de 1,7 GB), detecta con el preset «pp» de PaddleOCR, descarta regiones con confianza menor que 0,6, las agrupa en líneas por solapamiento vertical, parte una fila donde el hueco horizontal supera 3 veces la altura de línea (columnas) y ordena de izquierda a derecha. Las cajas se devuelven en píxeles de la imagen original.
- **Idiomas:** solo alfabeto latino (modelo `latin`).

## Actualizaciones

Solo las conoce el binario (`updates.rs`); el detalle y los motivos están en la [decisión 0009](decisiones/0009-actualizaciones-con-velopack.md).

- **Arranque:** `updates::init()` (`VelopackApp::build().run()`) es lo primero de `main`, antes del log: cuando Velopack instala o actualiza lanza la app con argumentos especiales y el proceso debe terminar ahí.
- **Búsqueda:** `updates::start` lanza un hilo de fondo (no tokio) si `check_updates` está activo en `config.toml` (por defecto sí). Consulta GitHub Releases sin prerelease y descarga la versión nueva. Si nawisimi no está instalada con Velopack (`cargo run`) no hace nada.
- **Aviso:** al terminar la descarga, `views::about::set_update` muestra en Configuración › Acerca de «La versión X se instalará al cerrar nawisimi.»
- **Instalación:** al salir del bucle de eventos, `updates::apply_on_exit` llama a `wait_exit_then_apply_updates` (sin reiniciar, sin ventanas): el actualizador de Velopack espera a que el proceso termine e instala. Los errores solo van al log.
- **Publicación:** `.github/workflows/release.yml` corre al subir un tag `vX.Y.Z` y publica con `vpk`.

## Edición de Microsoft Store

El mismo código, compilado con `--no-default-features` y empaquetado como MSIX ([decisión 0015](decisiones/0015-edicion-microsoft-store.md)). Hay dos diferencias independientes:

- **Al compilar** (`registry::HAS_UNOFFICIAL`): sin servicios no oficiales. El aviso de «sin servicios» pide configurar una API key, y «Acerca de» no menciona esos servicios.
- **Al ejecutar** (`package::is_packaged`): `updates.rs` no hace nada y se oculta «Actualizar automáticamente», porque actualiza la Store. `autostart.rs` usa la tarea de inicio del paquete (`StartupTask`) en vez de la clave `Run`. Si el usuario la bloqueó en el Administrador de tareas, solo él puede habilitarla; Configuración lo explica.

`packaging/msix/pack.ps1` arma el paquete: rechaza un ejecutable con servicios no oficiales, copia el motor con `install-engine.ps1` y calcula la versión del paquete. Lo ejecuta `.github/workflows/store.yml`, aparte de `release.yml`, y deja el `.msix` sin firmar como artefacto.

## Datos en disco

| Qué | Dónde |
| --- | --- |
| Configuración, sin secretos | `%APPDATA%\nawisimi\config.toml` |
| API keys | Administrador de credenciales de Windows |
| Historial | `%APPDATA%\nawisimi\history.sqlite3` |
| Logs | `%LOCALAPPDATA%\nawisimi-data\logs\` (un archivo por día, `nawisimi.AAAA-MM-DD.log`, se conservan 7) |
| Motor PaddleOCR y modelos | junto a `nawisimi.exe` (`current\nawisimi-ocr.exe`, `current\models\`); los instala Velopack con la app |

## Errores y logging

- Los crates de biblioteca definen errores tipados con `thiserror`. Por ejemplo, `ProviderError` distingue red, autenticación, límite de uso, idioma no soportado y respuesta inválida, para que la interfaz muestre un mensaje útil.
- El binario usa `anyhow` para errores de arranque y composición.
- El logging usa `tracing`, con `tracing-appender` para escribir a archivo.
- `logging::init()` (en `crates/nawisimi/src/logging.rs`) se llama al inicio de `main`. Escribe con un writer no bloqueante y rotación diaria (la fecha del archivo es UTC); `main` conserva el guardián hasta salir. Si no puede crear la carpeta, la app sigue sin logs. En compilaciones debug también escribe a stderr.
- Nivel por defecto: `info` para los crates `nawisimi*` y `warn` para el resto (`hyper`, `reqwest`, `rustls`, `h2`, `tungstenite`). La variable de entorno `NAWISIMI_LOG` (formato `EnvFilter`, por ejemplo `NAWISIMI_LOG=warn,nawisimi=debug`) reemplaza ese filtro.
- Privacidad: ningún log lleva texto del usuario (seleccionado, reconocido, traducido o del portapapeles), valores de configuración de proveedores, API keys ni URLs con consulta. Solo categorías, ids de proveedor, longitudes, duraciones y códigos de estado. Los errores de proveedores se registran por categoría (`app::error_kind`), no con su mensaje.
- Las API keys y los encabezados de autenticación se redactan antes de registrar cualquier petición. A STranslate se le reportó una API key escrita en texto plano en sus logs; aquí se evita desde el diseño.

## Pruebas

| Crate | Cómo se prueba |
| --- | --- |
| `nawisimi-core` | Pruebas unitarias del orquestador con proveedores falsos: paralelismo, cancelación, errores |
| `nawisimi-providers` y `-unofficial` | Servidor HTTP simulado (wiremock); en CI nunca se llama a APIs reales |
| `nawisimi-storage` | SQLite en memoria y un directorio temporal para el TOML |
| `nawisimi-platform-windows` | Mayormente pruebas manuales en Windows 11 |
| `nawisimi-ocr-protocol` | Ida y vuelta de cada mensaje, cortes a mitad de mensaje, tamaños inválidos y contadores que mienten |
| `nawisimi-ocr-paddle` | El ciclo de vida del proceso con un motor falso (`nawisimi-ocr-fake`): reutilización, cierre por inactividad, caídas, fallos de arranque y pausa, tiempos agotados (también al escribir), `shutdown` con un pedido en curso, AVX2, DirectML, archivos faltantes, Job Object. Pruebas `#[ignore]` con el motor real sobre `imgs\` (texto, memoria y una captura 4K) |
| `engines/nawisimi-ocr` | Orden de las cajas, filtro de confianza, ampliación y conversión BGRA; una prueba `#[ignore]` con los modelos sobre `imgs\`. Se corre con `run-cargo.ps1 test` |

CI en GitHub Actions sobre `windows-latest`: `cargo fmt --check`, `cargo clippy -- -D warnings` y `cargo test`, más otros dos trabajos en paralelo: lints y pruebas del binario sin servicios no oficiales, y lo mismo para `engines/nawisimi-ocr` (con `run-cargo.ps1`). Los releases se publican aparte, con `release.yml`, que además compila el motor y copia a `dist\` el motor, los modelos (verificados con SHA-256) y las DLL de la CRT.

## Convenciones

Nombres, idioma y escritura: [nomenclatura.md](nomenclatura.md). Un proveedor es un archivo y se activa agregándolo en `crates/nawisimi/src/registry.rs`.

## Validado en el prototipo

Detalle y mediciones en la [decisión 0005](decisiones/0005-resultado-del-prototipo.md).

- Atajos globales: `RegisterHotKey` directo con windows-rs, en un hilo propio con su `GetMessageW`.
- Capa de selección de captura: ventana de Slint sin marco con la foto congelada de la pantalla.
- Reproducción de audio: `MediaPlayer` de WinRT.
- Foco: con los atajos de selección y de captura (OCR) la ventana toma el foco después de leer el texto, para poder corregirlo. Si Windows no se lo da, queda visible sin foco y un clic la activa.
- Popup sin robar el foco: Slint crea la ventana sin activarla y `nawisimi-platform-windows` la muestra con `SW_SHOWNOACTIVATE` y `WS_EX_NOACTIVATE`.
