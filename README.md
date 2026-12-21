# tikray

Traductor de escritorio para Windows: traducción, OCR y lectura en voz alta, rápido y liviano. Escrito en Rust.

*Tikray* en quechua significa "transformar"; *t'ikray*, "traducir".

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-whitebg.png)](https://slint.dev)

## Estado

En desarrollo inicial. Todavía no hay una versión usable.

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

## Publicar una versión

1. Sube `version` en `[workspace.package]` de `Cargo.toml`, ejecuta `cargo check` (actualiza `Cargo.lock`) y haz commit de los dos archivos.
2. Crea el tag con la misma versión: `git tag vX.Y.Z`.
3. Súbelo: `git push origin vX.Y.Z`.

`.github/workflows/release.yml` compila, empaqueta con [Velopack](https://velopack.io) y publica el release en GitHub; falla si el tag y `Cargo.toml` no coinciden. Las instalaciones existentes descargan la versión nueva y la instalan al cerrar tikray ([decisión 0009](docs/decisiones/0009-actualizaciones-con-velopack.md)).

## Documentación

- [Arquitectura](docs/arquitectura.md): crates, carpetas, flujo de datos e hilos.
- [Nomenclatura](docs/nomenclatura.md): nombres, idioma y escritura.
- [Decisiones](docs/decisiones/README.md): por qué se eligió cada pieza importante.

## Licencia

[MIT](LICENSE). La interfaz usa [Slint](https://slint.dev) bajo su licencia Royalty-free ([decisión 0004](docs/decisiones/0004-licencia-de-slint.md)).
