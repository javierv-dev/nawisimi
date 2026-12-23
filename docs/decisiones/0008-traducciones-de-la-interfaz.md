# 0008. Traducciones de la interfaz

Fecha: 2026-12-21 · Estado: aceptada

## Contexto

La 1.0 tiene la interfaz en español e inglés. Toda la interfaz ya está escrita en español, en dos lugares: los archivos `.slint`, donde Slint traduce con `@tr`, y unas 70 líneas de Rust (avisos, errores, mensajes de Configuración), donde Slint no ofrece una macro de traducción.

## Decisión

- **Idioma base: español.** La frase visible es la clave de traducción (gettext), con las reglas de `docs/nomenclatura.md` («Textos traducibles»). Solo existe la traducción al inglés: `crates/nawisimi/lang/en/LC_MESSAGES/nawisimi.po`.
- **Slint:** traducciones incrustadas en el ejecutable (`with_bundled_translations`), sin contexto por defecto (`DefaultTranslationContext::None`), para que una frase repetida en varias ventanas se traduzca una sola vez. El idioma se elige con `slint::select_bundled_translation`: `"en"` para inglés y `""` para el español original.
- **Rust:** un módulo `i18n` con una función `tr` que busca la frase en el mismo `.po`, incrustado con `include_str!`. Así hay un solo archivo de traducción para todo.
- **Etiquetas de los proveedores:** siguen en inglés en el esquema (`SettingsSchema`); en español se traducen como hasta ahora y en inglés se muestran tal cual. Los nombres de idioma usan `Lang::english_name` en inglés.
- **Idioma de la interfaz:** `ui_lang` en `config.toml` con `system` (por defecto), `es` o `en`. Con `system`, español si Windows está en español y si no, inglés. Se cambia en Configuración › General.
- **Control:** una prueba revisa que cada `@tr` de los `.slint` y cada `tr("…")` de Rust tenga su traducción en el `.po`, y que el `.po` no guarde frases que ya no se usan. Así la CI avisa si alguien agrega un texto sin traducir.

## Consecuencias

- Agregar un idioma es agregar un `.po`; el código no cambia.
- Cambiar una frase en español obliga a actualizar su entrada en inglés: la prueba lo detecta.
- Al cambiar de idioma, los textos de Slint cambian enseguida; los que arma Rust se actualizan cuando su ventana se vuelve a dibujar.

## Descartado

- **Claves en inglés** (lo que pedía antes la nomenclatura): obligaba a reescribir toda la interfaz y a mantener también un `.po` de español.
- **Identificadores como clave** (`traducir_a`): si faltara una traducción, el usuario vería el identificador.
- **gettext en tiempo de ejecución** con archivos `.mo` aparte: más archivos que instalar, y en Windows no hay gettext del sistema.
- **Herramienta externa de extracción** (`slint-tr-extractor`): la prueba del `.po` cubre lo mismo para este tamaño sin instalar nada.
