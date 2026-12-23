# 0011. PaddleOCR como segundo motor de OCR, en un proceso aparte

Fecha: 2026-12-22 · Estado: aceptada

## Contexto

El OCR de Windows es rápido (unas decenas de milisegundos por captura) y no suma peso, pero se equivoca con texto de interfaz y de juegos. Un banco de pruebas (4 capturas reales de `imgs\`, mismo CER para los dos motores) midió:

| Motor | CER medio | Tiempo por captura | Memoria |
| --- | --- | --- | --- |
| OCR de Windows (nawisimi como estaba al medir, ampliación 2x) | 11,2 % | 10–60 ms | casi nada |
| OCR de Windows (mejor variante por imagen, «oráculo») | 7,2 % | 10–60 ms | casi nada |
| PaddleOCR PP-OCRv5 mobile, rec. latino, `oar-ocr` 0.12 | **0 %** | 100–640 ms | 250–460 MB mientras trabaja |

La mejor combinación de PaddleOCR fue: detección con el preset «pp» de PaddleOCR (lado mínimo 64, máximo 4000), imagen ampliada 2x (CatmullRom), orden propio de las cajas (agrupar por solapamiento vertical y ordenar de izquierda a derecha) y descartar regiones con confianza menor que 0,6. Sin el orden propio, el orden que da la crate dejaba el CER en 12 %.

Costos medidos o conocidos:

- **Memoria que no vuelve:** ONNX Runtime reserva 250–460 MB al cargar los modelos y trabajar, y no los devuelve al sistema mientras el proceso viva.
- **AVX2:** los binarios de ONNX Runtime que usa `ort` lo exigen; en un procesador sin AVX2 no funcionan.
- **CRT dinámica:** los binarios de `ort` están compilados con la CRT dinámica (`/MD`) y no enlazan con `crt-static`, que `.cargo/config.toml` fija para `nawisimi.exe` (decisión 0009).
- **Tamaño:** modelos de 12,9 MB, `ort` enlazado (decenas de MB) y las DLL de la CRT.

El usuario quiere la precisión, acepta la lentitud y exige que la memoria se libere después de usarlo.

## Decisión

**PaddleOCR es un motor opcional dentro del instalador, en un proceso aparte (`nawisimi-ocr.exe`). El OCR de Windows sigue siendo el motor por defecto y el respaldo.**

### Piezas y dependencias

```
nawisimi (binario) ──► nawisimi-ocr-paddle (adaptador: PaddleOcr: OcrProvider) ──► nawisimi-core
                                │
                                └──► nawisimi-ocr-protocol (formato de los mensajes, sin dependencias)
                                                  ▲
engines/nawisimi-ocr  (proceso aparte: oar-ocr + ort) ┘
```

- `crates/nawisimi-ocr-protocol`: los mensajes que viajan por stdin y stdout, su codificación y las constantes compartidas (nombres de los modelos, tiempo de inactividad). No depende de nada, para que el proceso del motor no arrastre `nawisimi-core` ni `tokio`. **Tiene una versión propia y fija (`0.1.0`), no la del workspace:** el `Cargo.lock` del motor guarda la versión de esta crate, y si siguiera a la de nawisimi cada versión nueva lo dejaría desactualizado y `release.yml` (que compila el motor con `--locked`) fallaría. Lo que versiona el formato de verdad es `PROTOCOL_VERSION`, que va en el saludo. `ci.yml` también usa `--locked` para el motor, así un `Cargo.lock` desactualizado se nota antes de una etiqueta.
- `crates/nawisimi-ocr-paddle`: el adaptador. Busca los archivos, lanza o reutiliza el proceso, lo mete en un Job Object y traduce la respuesta a `OcrResult`. Depende de `nawisimi-core` y del protocolo; no depende de ningún otro adaptador.
- `engines/nawisimi-ocr`: el ejecutable. **Fuera del workspace** de Cargo, con su propio `Cargo.lock`. Depende de `oar-ocr`, `ort` y del protocolo; no depende de `nawisimi-core`.
- `nawisimi-core` no cambia: no conoce procesos ni ONNX.

### Compilar con CRT dinámica

`.cargo/config.toml` fija `crt-static` para todo el workspace, y no hay forma de quitarlo por paquete. Se comprobó con `cargo build -v` que una `.cargo/config.toml` propia dentro de `engines/nawisimi-ocr` **no sirve**: Cargo une las `rustflags` de todas las configuraciones y rustc da `crt-static` por activo si aparece un `+crt-static` en cualquier lugar, aunque después venga un `-crt-static`. Lo que sí funciona es la variable de entorno `RUSTFLAGS`, que reemplaza todas las `rustflags` de las configuraciones. Por eso:

- El motor queda fuera del workspace (`exclude` en el `Cargo.toml` raíz): `cargo build --workspace`, `cargo test --workspace` y `cargo clippy --workspace` no lo tocan y siguen enlazando todo con `crt-static`.
- `engines/nawisimi-ocr/run-cargo.ps1 <subcomando de cargo>` fija `RUSTFLAGS="-C target-feature=-crt-static"` y ejecuta cargo desde esa carpeta (donde su `.cargo/config.toml` manda la salida a `target\ocr-engine`, dentro del `target\` del repositorio).
- El script devuelve `RUSTFLAGS` a como estaba cuando termina. Es necesario: corre en la sesión de quien lo llama, y si la variable se quedara puesta, el siguiente `cargo build` de nawisimi en esa misma sesión saldría con CRT dinámica (pasó una vez y se vio al revisar los imports de `nawisimi.exe`).
- `build.rs` del motor falla con un mensaje claro si detecta `crt-static`, para que no se compile por equivocación sin el script.
- `nawisimi.exe` sigue con `crt-static` y sin depender de `VCRUNTIME140.dll`.

### Protocolo

Binario, por stdin y stdout del proceso, con mensajes `[tipo u8][largo u32 LE][contenido]`. La imagen BGRA va tal cual con su ancho y alto (sin base64: 8 MB de imagen serían 11 MB de texto y una copia más). El motor responde con líneas (texto y caja en píxeles de la imagen original) o con un error tipado (sin AVX2, modelo faltante, fallo de ONNX Runtime, pedido inválido). El motor saluda al arrancar con la versión del protocolo; si no coincide, el adaptador lo descarta. El adaptador espera ese saludo **hasta 15 s** (un arranque en frío con el antivirus escaneando el ejecutable puede tardar varios segundos). El formato exacto está en la documentación de `nawisimi-ocr-protocol`.

### Memoria y ciclo de vida

- Cada pedido reutiliza el proceso si sigue vivo; si no, lanza uno nuevo (unos 300 ms de carga de modelos).
- **El proceso termina solo 30 s después de su último pedido** (`ENGINE_IDLE_TIMEOUT`). Al terminar, el sistema recupera toda la memoria.
- **Margen de 27 s:** el adaptador no reutiliza un motor que lleva sin usarse más del 90 % de ese tiempo (27 s de 30): está por cerrarse y un pedido que llegara justo entonces se perdería. Lo mata y lanza uno nuevo, **en ese orden**: nunca conviven dos procesos (con 250–460 MB cada uno).
- El motor termina también cuando nawisimi cierra su stdin (por ejemplo, si nawisimi se cae). Al elegir «Windows» en Configuración y al salir de nawisimi, el adaptador lo cierra de inmediato (antes de que el actualizador de Velopack reemplace la carpeta).
- **`shutdown` con un pedido en curso:** no lo espera (cerrar la app no debe esperar a una captura). Deja anotado que se cierre y **ese pedido mata al motor al terminar**. Quedan dos excepciones: si el pedido en curso se cuelga, el motor muere cuando se agota su tiempo (60 s) o antes, cuando termina nawisimi (el Job Object); y un pedido que llega justo después de `shutdown` lanza un motor nuevo, que se cierra solo a los 30 s.
- **Sin huérfanos:** el cierre por stdin es el camino normal (el motor termina limpio); el hijo entra además en un Job Object con `KILL_ON_JOB_CLOSE`, que cubre al motor colgado y cualquier caída de nawisimi: Windows lo mata al cerrarse el último handle. Si no se pudo crear el Job Object, queda el cierre por stdin.
- **Sin ventana de consola ni cuadros de error:** se lanza con `CREATE_NO_WINDOW`, y con el modo de errores del proceso en `SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX` (que el hijo hereda) solo mientras se lanza: así Windows no muestra «falta una DLL» ni el cuadro de una caída nativa, y la falla llega como un proceso que termina sin saludar.
- **Tiempos límite:** todo lo que espera al motor tiene uno. Escribir el pedido y recibir la respuesta comparten 60 s; la escritura va en un hilo aparte y, si pasa el tiempo, se mata al motor, lo que rompe la tubería y libera al hilo (un motor que no lee su entrada ya no deja la captura colgada). Si el motor murió entre dos pedidos, o se cerró justo cuando llegaba uno, el adaptador lanza otro y repite el pedido una vez.
- **Fallos de arranque:** si el motor no saluda, o muere o se cuelga en su primer pedido, cuenta como un fallo de arranque. **Tras 2 seguidos** (`START_FAILURES_BEFORE_COOLDOWN`) no se vuelve a lanzar durante **5 minutos** (`START_COOLDOWN`): las capturas van directo al OCR de Windows con el aviso, sin esperar. Pasado el tiempo se intenta una vez más; un pedido que sale bien pone el contador en cero.

### Archivos, AVX2 y respaldo

- **Ubicación:** `nawisimi-ocr.exe` y la carpeta `models\` van junto a `nawisimi.exe` (en la instalación de Velopack, `current\`). La variable `NAWISIMI_OCR_DIR` apunta a otra carpeta con la misma estructura (para desarrollar).
- **AVX2:** el motor lo comprueba antes de tocar `ort` y responde con un error claro (la comprobación que vale); el adaptador lo recuerda y no vuelve a lanzar el proceso en esa sesión, y además lo consulta en nawisimi antes de lanzar nada para no gastar un proceso.
- **`DirectML.dll`:** antes de lanzar, el adaptador comprueba que exista (junto al motor o en `System32`); si no, PaddleOCR queda como no disponible sin lanzar nada, porque el cargador de Windows lo detendría antes de `main`. Configuración › General avisa cuando se elige PaddleOCR y no está disponible (falta el motor o un modelo, no hay AVX2 o falta `DirectML.dll`).
- **Ajuste:** `ocr_engine` en `config.toml`, con los mismos ids estables de los proveedores: `windows-ocr` (por defecto) o `paddle-ocr`. `windows` y `paddle`, como se escribió al principio, se leen como alias y quedan con el id la próxima vez que se guarda la configuración. «Motor de OCR» en Configuración › General.
- **Respaldo:** si PaddleOCR falla por cualquier causa (falta el motor, no hay AVX2, error de ONNX, tiempo agotado) **o responde bien pero sin texto** (su filtro de confianza puede descartar todo lo que leyó), la misma captura se reconoce con el OCR de Windows y la ventana avisa con un mensaje discreto. Si PaddleOCR no devolvió texto y el OCR de Windows también falla, vale la respuesta vacía de PaddleOCR (no hubo ningún error que mostrar). Nunca bloquea.
- **Columnas:** si en una fila hay un hueco horizontal mayor que 3 veces la altura de la línea, la fila se parte en una línea por tramo; sin eso, dos columnas con las líneas a la misma altura salían mezcladas en una sola. Las columnas se leen fila por fila (primero el tramo de la izquierda y después el de la derecha, y luego la fila siguiente), no columna por columna.
- **Tamaño de la captura:** el motor procesa como máximo 2,5 megapíxeles (`MAX_PROCESSED_PIXELS`): amplía hasta 2x una captura chica (como antes) y reduce una grande (una 4K se procesa a 0,55x). Ver «Medido».
- **Idiomas:** el modelo es el de alfabeto latino (español, inglés, francés, alemán, italiano, portugués, neerlandés, polaco, turco, indonesio, vietnamita). Para otros alfabetos hay que usar el OCR de Windows.

### Distribución

`release.yml` compila el motor con `run-cargo.ps1` (con `--locked`) y llama a `engines/nawisimi-ocr/install-engine.ps1 -Destination dist`, el mismo script que usa el desarrollo local. El script copia junto a `nawisimi.exe`: `nawisimi-ocr.exe`; `models\` con los tres archivos, descargados del release v0.3.0 de `GreatV/oar-ocr` **verificando su SHA-256** (los hashes están en `models.sha256`; si uno no coincide, no se instala y el release falla); las DLL de la CRT de Visual C++ (`vcruntime140.dll`, `vcruntime140_1.dll`, `msvcp140.dll`, `msvcp140_1.dll`) en despliegue local, de la carpeta de redistribuibles de Visual Studio (`VCToolsRedistDir` o `vswhere`); y el aviso de licencias de terceros. Al final comprueba que `nawisimi-ocr.exe --version` arranca. No se copia `DirectML.dll`: la que carga el motor es la del sistema (el banco lo comprobó). `vpk pack --packDir dist` incluye todo lo que hay en `dist\` (solo excluye los `.pdb` por defecto) y lo instala en `current\`.

`ci.yml` tiene un segundo trabajo, en paralelo, que corre `fmt`, `clippy` y las pruebas del motor con `run-cargo.ps1`. No usa caché: `ort-sys` baja su biblioteca a una carpeta fuera de `target`, y restaurar solo `target` dejaría un enlace roto.

### Licencias

`oar-ocr` es Apache-2.0. Los modelos son conversiones a ONNX de PP-OCRv5 de PaddlePaddle/PaddleOCR (Apache-2.0). ONNX Runtime es MIT y `ort` es Apache-2.0 o MIT. Las DLL de la CRT son redistribuibles con la aplicación (despliegue local de Visual Studio). El README lo menciona y `THIRD-PARTY-NOTICES.md` se instala junto a `nawisimi-ocr.exe`; remite a los textos de las licencias en vez de incluirlos.

## Consecuencias

- **El instalador pesa más:** el motor, los modelos y las DLL suman unos MB al paquete (la medición final está en la sección «Medido» de abajo). Los deltas de Velopack repiten los modelos solo si cambian.
- **Memoria:** mientras trabaja, el proceso del motor usa 250–460 MB; 30 s después de la última captura, 0. La app principal no crece.
- **Más lento:** 100–640 ms por captura, más ~300 ms si hay que lanzar el proceso. Con el OCR de Windows, unas decenas de milisegundos. Por eso no es el motor por defecto.
- **Requiere AVX2** (procesadores de 2013–2015 en adelante). Sin él, PaddleOCR no funciona y se avisa.
- **Requiere `DirectML.dll` en el sistema** (viene con Windows 10 1903 y posteriores): el `ort` que se enlaza la importa y el motor no se copia con una. En un Windows sin ella el proceso no arranca: el adaptador lo comprueba antes de lanzar, deja PaddleOCR como no disponible y las capturas van al OCR de Windows. `install-engine.ps1` omite la comprobación `--version` (con un aviso) en un equipo que no la tenga, como puede pasar con un runner de CI.
- **Solo alfabeto latino.** Un texto en chino, japonés, coreano, ruso, árabe, hindi, tailandés o ucraniano da basura con este modelo: con esos idiomas conviene el OCR de Windows. El motor de Windows se elige a mano; no hay detección del alfabeto.
- **Dos mecanismos de compilación:** el motor se compila fuera del workspace y con un script. CI y `release.yml` lo hacen aparte; `cargo test --workspace` no lo prueba.
- **Actualización de Velopack:** el motor está dentro de `current\`. nawisimi lo cierra antes de que el actualizador reemplace la carpeta.
- **Sin firma de código**, igual que `nawisimi.exe`: SmartScreen y los antivirus pueden mirar con desconfianza un segundo ejecutable.
- **Dependencia de `oar-ocr`** (proyecto pequeño) y de que `ort` siga publicando binarios de ONNX Runtime. Los modelos se descargan de su release oficial y se verifican con hash; si el hash cambia, el release falla en vez de publicar otra cosa.

## Descartado

- **Enlazar `ort` dentro de `nawisimi.exe`:** choca con `crt-static` (decisión 0009), la memoria no se devolvería nunca mientras la app esté abierta (días, en la bandeja), un procesador sin AVX2 mataría a la app entera, y `ort` y sus dependencias alargarían la compilación y el arranque de todos, aunque no usen PaddleOCR.
- **Descargar el motor y los modelos la primera vez que se elija:** necesita red (y proxy) justo cuando el usuario pidió algo; hay que verificar, reintentar y actualizar versiones aparte de Velopack, y un `.exe` descargado en caliente es lo que más desconfianza da a SmartScreen y a los antivirus. El peso extra del instalador (unos MB) es menor que esa complejidad.
- **`ort` con `load-dynamic` y `crt-static`:** permitiría compilar el motor con `crt-static` (sin el script), pero `onnxruntime.dll` necesita igual las DLL de la CRT dinámica, sumaría una DLL más de decenas de MB y es fácil que Windows cargue otra `onnxruntime.dll` que trae en `System32`. No evita el proceso aparte (memoria, AVX2) ni ahorra archivos.
- **El motor como biblioteca dinámica (`.dll`) cargada en nawisimi:** no libera memoria ni aísla la caída por AVX2.
- **JSON por líneas con la imagen en base64:** más CPU y memoria que enviar los bytes; el protocolo binario es igual de sencillo de probar.
- **Otros motores** (no se midieron aquí): Tesseract necesita datos de entrenamiento por idioma y una biblioteca de C++, y suele rendir peor que PP-OCR con texto de pantalla; RapidOCR usa los mismos modelos de PP-OCR sobre ONNX Runtime, así que traería los mismos costos con otra envoltura; EasyOCR (PyTorch) exige Python y cientos de MB; los modelos en la nube se descartan porque el OCR debe funcionar sin enviar capturas a servidores.
- **Modelo multilenguaje (chino/japonés/inglés) en vez del latino:** pesa el doble (16,6 MB solo el reconocedor) y en las 4 capturas no mejoró el latino. Queda como mejora futura con una elección de idioma.
- **Separar `models\` en un paquete aparte:** complica la actualización y no pesa tanto.

## Medido

En el equipo de desarrollo, con el motor real y las 4 capturas de `imgs\` (prueba `real_engine` de `nawisimi-ocr-paddle`):

| Qué | Valor |
| --- | --- |
| Texto reconocido | Idéntico al esperado en las 4 capturas (CER 0 %), con las cajas dentro de la imagen |
| Primera captura (lanza el proceso, carga los modelos y reconoce) | 518 ms |
| Capturas siguientes con el proceso vivo | 119 ms, 140 ms y 589 ms (la de 4 líneas) |
| Memoria del proceso del motor | 120 MB tras la primera captura; 276 MB tras la de 4 líneas |
| Tras la inactividad | El proceso termina solo y su memoria vuelve al sistema (prueba con 3 s; en producción son 30 s) |

Tamaño que suma al paquete de instalación:

| Archivo | Sin comprimir |
| --- | --- |
| `nawisimi-ocr.exe` | 27,4 MB |
| `models\` (3 archivos) | 12,9 MB |
| `vcruntime140.dll`, `vcruntime140_1.dll`, `msvcp140.dll`, `msvcp140_1.dll` | 0,8 MB |
| **Total** | **41,1 MB** (unos 20,7 MB comprimidos con deflate; `nawisimi.exe` solo, unos 14,1 MB) |

Con una pantalla **4K (3840x2160)** hecha repitiendo la captura de 4 líneas hasta llenarla (prueba `a_4k_capture_stays_within_the_memory_budget`; memoria máxima = máximo de memoria física del proceso; privada = la que tiene reservada):

| Píxeles que se procesan | Memoria máxima | Memoria privada | Tiempo (con lanzar el motor) | Líneas |
| --- | --- | --- | --- | --- |
| Sin límite (4K entera, 8,3 MP; así estaba) | 1737 MB | 2291 MB | 9,8 s | 44 |
| Tope de 4 MP (0,69x) | 975 MB | 1234 MB | 9,3 s | 92 |
| **Tope de 2,5 MP (0,55x), el que quedó** | **668 MB** | **703 MB** | 9,1 s | 90 |
| 4K casi vacía (una captura en un fondo liso), con el tope de 2,5 MP | 591 MB | 636 MB | 1,5 s | 4 |

Sin límite pasaba de 1 GB (y la 4K llena daba la mitad de las líneas); con 4 MP la memoria privada seguía pasando de 1 GB; con **2,5 MP** quedan unos 700 MB, con margen. La memoria crece unos 170–250 MB por megapíxel sobre una base de 120 MB. Una captura 4K entera de texto denso tarda unos 9 s (lo que cuesta es leer las 90 líneas); una región del tamaño de las de uso normal, entre 0,1 y 0,6 s. Una pantalla Full HD (2,07 MP) apenas se amplía (1,1x). El tope no afecta a las capturas chicas: hasta 625 000 píxeles (por ejemplo 1000x625) se amplían 2x, como en las cuatro de `imgs\`, que dan el mismo texto.

`nawisimi.exe` crece 217 KB (el adaptador) y sigue sin importar `VCRUNTIME140.dll`; `nawisimi-ocr.exe` importa las cuatro DLL de la CRT que se copian a su lado, más `DirectML.dll`, `d3d12.dll`, `dxgi.dll`, `dbghelp.dll` y `setupapi.dll`, que son del sistema. Compilar el motor desde cero tarda unos 3–4 minutos con 4 hilos.
