# 0009. Actualizaciones con Velopack

Fecha: 2026-12-21 · Estado: aceptada

## Contexto

La 1.0 se distribuye como un instalador de Windows y debe actualizarse sola, sin pedirle nada al usuario ni interrumpirlo: tikray vive en la bandeja y se usa varias veces al día. No hay presupuesto para firma de código ni para un servidor propio de actualizaciones.

## Decisión

- **Velopack** (crate `velopack` 1.2.161 y herramienta `vpk` de la misma versión) para instalar y actualizar. Solo lo conoce el binario `tikray` (`src/updates.rs`): es distribución, no dominio, así que no entra en `tikray-core` ni en los adaptadores.
- **Fuente de versiones: GitHub Releases** del repositorio (`repository` de `Cargo.toml`), sin prerelease y sin token: los repositorios públicos no lo piden (límite de 60 consultas por hora por IP; tikray consulta una vez al arrancar).
- **Comportamiento «avisar y aplicar al salir»:**
  1. Al arrancar, si el ajuste «Buscar actualizaciones automáticamente» está activo (lo está por defecto) y la app está instalada con Velopack, un hilo de fondo busca una versión nueva y la descarga.
  2. Al terminar la descarga, Configuración › Acerca de muestra «La versión X se instalará al cerrar tikray.» No hay notificaciones del sistema ni diálogos.
  3. Al cerrar tikray (bandeja › Salir), `UpdateManager::wait_exit_then_apply_updates(…, restart = false)` lanza el actualizador de Velopack, que espera a que el proceso termine, instala y no reinicia la app. Salir nunca se bloquea ni falla por esto: si el actualizador no arranca, solo queda un aviso en el log.
- **Si no hay instalación de Velopack** (por ejemplo con `cargo run`) no se hace nada y solo se deja una línea de depuración.
- **Errores** de red o de Velopack: únicamente un `warn` en el log. Nunca molestan al usuario.
- **Ícono:** `vpk pack --icon crates/tikray/assets/tikray.ico` lo pone en el instalador y en los accesos directos; el mismo `.ico` se incrusta en `tikray.exe` con `winresource` desde `build.rs`.
- **Versión:** la de `[workspace.package]` en `Cargo.toml`. El flujo de publicación (`.github/workflows/release.yml`) corre al subir un tag `vX.Y.Z`, falla si el tag y `Cargo.toml` no coinciden, compila en release y publica con `vpk`.
- **Deltas:** el flujo baja el release anterior (`vpk download github`) para que `vpk pack` genere paquetes delta y las actualizaciones pesen poco. Si no hay releases previos, sigue sin ellos.

## Consecuencias

- Una descarga que no llegó a terminar no se aplica. Si tikray se cierra sin pasar por «Salir» (corte de luz, fin de sesión), `VelopackApp::run` aplica y reinicia la app en el siguiente arranque.
- El usuario no elige cuándo se instala: es al cerrar. Un botón «Buscar ahora» o «Reiniciar para actualizar» queda para más adelante.
- Sin firma de código, Windows SmartScreen puede advertir al descargar y ejecutar el instalador.
- Si hay una versión descargada y se abre tikray otra vez (por ejemplo desde el menú Inicio con la app ya abierta), `VelopackApp::run` la instala antes de la comprobación de instancia única: cierra la copia abierta y abre la nueva versión. Se acepta: es raro y termina en la versión nueva.
- Velopack descarga con su propio cliente HTTP: no usa el proxy configurado en tikray. Detrás de un proxy obligatorio, la búsqueda falla y solo queda un `warn` en el log.
- `%LOCALAPPDATA%\tikray` es solo de Velopack: si existe antes de instalar, el instalador se niega. Por eso los logs van en `%LOCALAPPDATA%\tikray-data\logs` y la configuración y el historial en `%APPDATA%\tikray`; desinstalar no los borra.
- El ejecutable se compila con el runtime de C estático (`.cargo/config.toml`) para no depender de `VCRUNTIME140.dll`, que un Windows recién instalado puede no tener.
- Hay que subir la versión de `Cargo.toml` antes de cada tag; el flujo lo verifica.
- Velopack suma dependencias al binario (HTTP, zip y compresión); se aceptan por no tener que escribir ni mantener un actualizador propio.

## Descartado

- **Actualizador propio** (descargar el exe y reemplazarlo): reemplazar un ejecutable en uso, deltas, rollback y accesos directos son un proyecto aparte.
- **MSIX o Microsoft Store:** exige firma o cuenta de desarrollador, y limita el acceso a la bandeja y a los atajos globales.
- **Otros actualizadores** (Squirrel.Windows, WinSparkle, `self_update`): Squirrel está abandonado, WinSparkle trae su propia interfaz y `self_update` solo reemplaza el ejecutable, sin instalador ni deltas.
- **Reiniciar la app al terminar la descarga:** interrumpe a quien está traduciendo; por eso se aplica al salir.
- **Notificaciones o diálogos para avisar:** para una herramienta de bandeja, el aviso va dentro de la interfaz y sin interrumpir.
