# nawisimi

Traductor de escritorio para Windows: traducción, OCR y lectura en voz alta, rápido y liviano. Escrito en Rust.

El nombre une dos palabras del quechua: *ñawi* (ojo) y *simi* (boca, lengua).

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-whitebg.png)](https://slint.dev)

## Estado

En desarrollo, con versiones de prueba en [Releases](https://github.com/javierv-dev/nawisimi/releases): descarga `nawisimi-stable-Setup.exe`. Hasta la versión 0.2.0 se llamó *tikray*; si la tienes instalada, desinstálala antes ([decisión 0012](docs/decisiones/0012-cambio-de-nombre.md)).

### Ediciones

| | GitHub | Microsoft Store (en preparación) |
| --- | --- | --- |
| Traducción | Google web, Microsoft Edge, DeepL y servicios compatibles con OpenAI | DeepL y servicios compatibles con OpenAI, con tu propia clave de API |
| Voz | Edge y Windows | Windows |
| Actualizaciones | Las busca nawisimi | Microsoft Store |
| Aviso de SmartScreen al instalar | Sí, no tiene firma | No, la firma Microsoft |

Conviene instalar solo una. Si usas las dos, solo una puede estar abierta y la de la Store usa la configuración y el historial que ya existan. Al desinstalar la de la Store se borran la configuración y el historial que ella creó ([decisión 0015](docs/decisiones/0015-edicion-microsoft-store.md)).

Qué datos se guardan y cuáles se envían: [política de privacidad](docs/privacidad.md).

## Requisitos

- Windows 11. Windows 10 debería funcionar, pero no se prueba.
- [Rust](https://rustup.rs) estable. La versión y los componentes se instalan solos desde `rust-toolchain.toml`.
- Herramientas de compilación de C++ de Visual Studio (MSVC).

## Comandos

| Qué | Comando |
| --- | --- |
| Ejecutar | `cargo run` |
| Compilar para distribuir | `cargo build --release` |
| Pruebas | `cargo test --workspace` |
| Formato | `cargo fmt --all` |
| Lints | `cargo clippy --workspace --all-targets -- -D warnings` |

Antes de cada commit: formato, lints y pruebas sin errores.

## Motor PaddleOCR (opcional)

nawisimi reconoce el texto de las capturas con el OCR de Windows. En Configuración › General se puede elegir PaddleOCR, que es más preciso pero más lento y usa más memoria mientras trabaja. Corre en un proceso aparte (`nawisimi-ocr.exe`), que se cierra solo 30 s después de la última captura; si no está disponible o falla, se usa el OCR de Windows ([decisión 0011](docs/decisiones/0011-motor-paddleocr.md)).

El motor está fuera del workspace y se compila con la CRT dinámica (nawisimi.exe usa la estática), así que se usa el script `run-cargo.ps1` en vez de `cargo` a secas, siempre en PowerShell:

```powershell
# Compila el motor (sale a target\ocr-engine\release\nawisimi-ocr.exe)
.\engines\nawisimi-ocr\run-cargo.ps1 build --release
# Lo deja junto a nawisimi.exe con los modelos (los descarga y verifica su SHA-256) y las DLL de la CRT
.\engines\nawisimi-ocr\install-engine.ps1 -Destination target\release
cargo build --release
target\release\nawisimi.exe
```

Con `cargo run` (debug) se usa `-Destination target\debug`, o se apunta la variable de entorno `NAWISIMI_OCR_DIR` a cualquier carpeta que tenga `nawisimi-ocr.exe` y `models\` (nawisimi la lee en cada captura, sin reiniciar).

| Qué | Comando |
| --- | --- |
| Lints del motor | `.\engines\nawisimi-ocr\run-cargo.ps1 clippy --all-targets '--' -D warnings` (las comillas en `'--'` son necesarias en PowerShell) |
| Pruebas del motor | `.\engines\nawisimi-ocr\run-cargo.ps1 test` |
| Prueba con los modelos reales (necesita `target\release` preparado como arriba) | `.\engines\nawisimi-ocr\run-cargo.ps1 test '--' --ignored` y `cargo test -p nawisimi-ocr-paddle --test real_engine -- --ignored --nocapture` |
| Formato del motor | `cargo fmt --manifest-path engines/nawisimi-ocr/Cargo.toml --check` |

`cargo build`, `cargo test --workspace` y `cargo clippy --workspace` no tocan el motor. Si se compila sin `run-cargo.ps1`, `build.rs` falla con un mensaje que lo explica. El motor exige un procesador con AVX2.

## Publicar una versión

1. Sube `version` en `[workspace.package]` de `Cargo.toml`, ejecuta `cargo check` (actualiza `Cargo.lock`) y haz commit de los dos archivos. El motor PaddleOCR y `nawisimi-ocr-protocol` tienen versión propia: no se tocan y `engines/nawisimi-ocr/Cargo.lock` no cambia (`release.yml` lo compila con `--locked`).
2. Crea el tag con la misma versión: `git tag vX.Y.Z`.
3. Súbelo: `git push origin vX.Y.Z`.

`.github/workflows/release.yml` compila, empaqueta con [Velopack](https://velopack.io) y publica el release en GitHub; falla si el tag y `Cargo.toml` no coinciden. Las instalaciones existentes descargan la versión nueva y la instalan al cerrar nawisimi ([decisión 0009](docs/decisiones/0009-actualizaciones-con-velopack.md)).

### En Microsoft Store

El mismo tag lanza `.github/workflows/store.yml`, que también se puede ejecutar a mano. Arma el paquete sin firmar y lo deja como artefacto `nawisimi-store`:

1. Descarga el artefacto: `gh run download <id> -n nawisimi-store`.
2. En [Partner Center](https://partner.microsoft.com/dashboard/products/9NFMDPQJH0MG/overview), crea un envío, sube el `.msix` y publícalo. Microsoft lo revisa y lo firma.

El paquete lleva otra versión, porque la Store no admite que empiece por 0: se suma 1 al primer número y se añade un 0 al final (0.4.3 → 1.4.3.0). Las prerelease no se empaquetan.

Para armarlo en tu equipo hace falta [WinApp CLI](https://github.com/microsoft/winappCli) (`winget install Microsoft.WinAppCli`):

```powershell
cargo build --release --locked -p nawisimi --no-default-features
.\engines\nawisimi-ocr\run-cargo.ps1 build --release --locked
.\packaging\msix\pack.ps1 -Executable target\release\nawisimi.exe
```

## Documentación

- [Arquitectura](docs/arquitectura.md): crates, carpetas, flujo de datos e hilos.
- [Nomenclatura](docs/nomenclatura.md): nombres, idioma y escritura.
- [Decisiones](docs/decisiones/README.md): por qué se eligió cada pieza importante.

## Licencia

[MIT](LICENSE). La interfaz usa [Slint](https://slint.dev) bajo su licencia Royalty-free ([decisión 0004](docs/decisiones/0004-licencia-de-slint.md)).

### Componentes de terceros

El instalador incluye el motor opcional de PaddleOCR (el aviso completo está en [`THIRD-PARTY-NOTICES.md`](engines/nawisimi-ocr/THIRD-PARTY-NOTICES.md) y se instala junto a `nawisimi.exe`):

- [oar-ocr](https://github.com/GreatV/oar-ocr) (Apache-2.0) y los modelos PP-OCRv5 convertidos a ONNX por ese proyecto, que vienen de [PaddleOCR](https://github.com/PaddlePaddle/PaddleOCR) de PaddlePaddle (Apache-2.0). Se descargan del release v0.3.0 de oar-ocr y se verifican con SHA-256 ([`models.sha256`](engines/nawisimi-ocr/models.sha256)).
- [ONNX Runtime](https://github.com/microsoft/onnxruntime) (MIT), enlazado en `nawisimi-ocr.exe` a través de la crate [`ort`](https://github.com/pykeio/ort) (Apache-2.0 o MIT). Usa `DirectML.dll` del sistema.
- Las DLL de la CRT de Visual C++ (`vcruntime140.dll`, `vcruntime140_1.dll`, `msvcp140.dll`, `msvcp140_1.dll`), redistribuidas con la aplicación según las condiciones de licencia de Visual Studio.
