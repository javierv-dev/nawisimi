# Nomenclatura

Reglas de nombres y de escritura. Ante la duda, elegir el nombre más claro aunque sea más largo.

## Idioma

| Qué | Idioma | Ejemplo |
| --- | --- | --- |
| Código: tipos, funciones, variables, archivos | Inglés | `TranslateProvider`, `selection.rs` |
| Comentarios, documentación, commits | Español | `// Cancela la petición anterior antes de empezar` |
| Textos de la interfaz | Español: la frase visible es la clave de `@tr` (ver «Textos traducibles») | `@tr("Copiar")` |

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
| Crate | `nawisimi-` + área, kebab-case | `nawisimi-storage` |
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

### Textos traducibles

Las traducciones usan gettext (el sistema de Slint): lo que va en `@tr("…")` es a la vez el texto en español que se muestra y la clave para buscar su traducción. Por eso es una frase normal, con espacios, y no un identificador como `traducir_a`: si faltara una traducción, se vería la frase y no el identificador.

| Regla | Bien | Mal |
| --- | --- | --- |
| El texto exacto que ve el usuario, en español neutro, con tildes, `¿`, `¡` y `ñ` | `@tr("¿Borrar el historial?")` | `@tr("borrar_historial")` |
| Los datos variables van con `{}`, nunca pegando trozos: el orden de las palabras cambia entre idiomas | `@tr("Copiado hace {} s", seconds)` | `@tr("Copiado hace ") + seconds` |
| Si la misma frase significa cosas distintas según el lugar, se agrega un contexto antes de `=>` | `@tr("Archivo" => "Abrir")` | Dos `@tr("Abrir")` con sentidos distintos |
| Una frase repetida se escribe igual en todos lados, para que se traduzca una sola vez | `@tr("Guardar")` en todas las ventanas | `@tr("Guardar")` y `@tr("Guardar.")` |

Los textos que arma Rust siguen las mismas reglas con `i18n::tr("…")` y `i18n::tr_args("… {}", &[&dato])`; los mensajes de los logs no se traducen.

Cambiar una frase en español cambia su clave: la traducción al inglés queda marcada como pendiente hasta revisarla.

## Datos

| Elemento | Forma | Ejemplo |
| --- | --- | --- |
| Id de proveedor (en config e historial) | kebab-case, estable para siempre | `deepl`, `openai-compat`, `windows-ocr` |
| Clave del `config.toml` | snake_case | `default_target_lang` |
| Tabla SQLite | snake_case, plural | `history_entries` |
| Columna SQLite | snake_case; fechas con `_at`, booleanos con `is_` | `created_at`, `is_favorite` |

Un id de proveedor no se renombra: está guardado en la configuración y el historial de los usuarios.

## Ejecutables

Todo ejecutable propio se llama `nawisimi.exe` o `nawisimi-<función>.exe`, con la función en kebab-case: `nawisimi-ocr.exe`. Así una sola regla con comodín (`nawisimi*.exe`) los identifica, por ejemplo en una excepción del antivirus. `Update.exe` es de Velopack y no se puede renombrar.

## Git

- **Commits:** Conventional Commits, prefijo en inglés y mensaje en español. Ejemplo: `feat: agrega el proveedor de DeepL`.
- **Prefijos:** `feat`, `fix`, `docs`, `refactor`, `test`, `chore`, `ci`.
- **Ramas:** se trabaja directo en `main`, sin otras ramas.
