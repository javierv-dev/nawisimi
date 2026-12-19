# Nomenclatura

Reglas de nombres y de escritura. Ante la duda, elegir el nombre más claro aunque sea más largo.

## Idioma

| Qué | Idioma | Ejemplo |
| --- | --- | --- |
| Código: tipos, funciones, variables, archivos | Inglés | `TranslateProvider`, `selection.rs` |
| Comentarios, documentación, commits | Español | `// Cancela la petición anterior antes de empezar` |
| Textos de la interfaz | Claves en inglés, traducidas con `@tr` de Slint | `@tr("Copy")` |

## Escritura

- **Compacta:** decir cada cosa una vez, sin relleno ni introducciones.
- **Entendible:** frases cortas y palabras simples. Un término técnico poco común se explica la primera vez que aparece.
- **Comentarios:** explican el porqué, no repiten lo que el código dice.
  - Mal: `// incrementa el contador`
  - Bien: `// La API cuenta desde 1, no desde 0`
- Si compacta y entendible chocan, gana entendible.

## Código Rust

| Elemento | Forma | Ejemplo |
| --- | --- | --- |
| Crate | `tikray-` + área, kebab-case | `tikray-storage` |
| Módulo y archivo | snake_case | `openai_compat.rs` |
| Tipo, trait, enum | PascalCase | `OcrResult` |
| Función, variable | snake_case | `recognize_region` |
| Constante | SCREAMING_SNAKE_CASE | `MAX_HISTORY_ENTRIES` |

### Sufijos con significado fijo

| Sufijo | Significa | Ejemplo |
| --- | --- | --- |
| `Provider` | Contrato de un servicio (trait del núcleo) | `TtsProvider` |
| `Request` | Datos de entrada de una operación | `TranslateRequest` |
| `Event` | Mensaje que se emite mientras algo ocurre | `TranslateEvent` |
| `Result` | Resultado de dominio (no `std::result::Result`) | `OcrResult` |
| `Error` | Tipo de error de un crate o área | `ProviderError` |

Un proveedor concreto se nombra por el servicio, sin sufijo: `DeepL`, `OpenAiCompat`, `WindowsOcr`.

### Abreviaturas

Solo las de uso universal: `ocr`, `tts`, `http`, `url`, `id`, `ui`. Nada de `cfg`, `mgr`, `svc` ni `tmp`; se escribe `config`, `manager`, `service`, `temporary`.

## Interfaz (Slint)

| Elemento | Forma | Ejemplo |
| --- | --- | --- |
| Archivo | kebab-case | `main-window.slint` |
| Componente | PascalCase | `ResultCard` |
| Propiedad y callback | kebab-case (convención de Slint) | `source-text`, `copy-clicked` |

## Datos

| Elemento | Forma | Ejemplo |
| --- | --- | --- |
| Id de proveedor (en config e historial) | kebab-case, estable para siempre | `deepl`, `openai-compat`, `windows-ocr` |
| Clave del `config.toml` | snake_case | `default_target_lang` |
| Tabla SQLite | snake_case, plural | `history_entries` |
| Columna SQLite | snake_case; fechas con `_at`, booleanos con `is_` | `created_at`, `is_favorite` |

Un id de proveedor no se renombra: está guardado en la configuración y el historial de los usuarios.

## Git

- **Commits:** Conventional Commits, prefijo en inglés y mensaje en español. Ejemplo: `feat: agrega el proveedor de DeepL`.
- **Prefijos:** `feat`, `fix`, `docs`, `refactor`, `test`, `chore`, `ci`.
- **Ramas:** `prefijo/descripcion-corta`. Ejemplo: `feat/proveedor-deepl`.
- **Rama principal:** `main`.
