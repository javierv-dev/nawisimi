# 0012. El proyecto pasa a llamarse nawisimi

Fecha: 2026-12-23 · Estado: aceptada

## Contexto

Hasta la versión 0.2.0 el proyecto se llamó `tikray`. Ese nombre ya lo usa otro software (mytikray.com, integración de tiendas en línea con ERP) y es una marca registrada en Perú en la clase 42, la de servicios de tecnología y desarrollo de software. Al elegirlo solo se había mirado crates.io y GitHub.

## Decisión

- **Nombre:** `nawisimi`, del quechua *ñawi* (ojo) y *simi* (boca, lengua). Se escribe en minúsculas y sin «ñ», para que sirva en repositorios, crates y rutas.
- **Comprobado el 2026-12-23:** sin marcas iguales en la base de la OMPI (que incluye Perú) ni una parecida que se confunda con el nombre completo; libre en crates.io, npm, PyPI, Microsoft Store y GitHub; `.com`, `.app` y `.dev` sin registrar. No reemplaza una consulta a INDECOPI.
- **Alcance:** cambia todo a la vez: crates, ejecutables, variables de entorno (`NAWISIMI_*`), identificador de Velopack, carpetas de datos, servicio del Administrador de credenciales, textos y repositorio. Los documentos anteriores, incluidas las decisiones, ya usan el nombre nuevo.
- **Canal de Velopack `stable`** en vez de `win`: Velopack no compara el identificador del paquete, así que una instalación anterior habría tomado la 0.3.0 como actualización suya (GitHub redirige el repositorio renombrado). Cada app solo lee `releases.<canal>.json` de su canal.
- **Sin migración automática:** para Windows es otra aplicación. Quien tenía la anterior la desinstala e instala nawisimi.
- **El ícono no cambia:** la «T» se lee como «traducir».

## Consecuencias

- Las versiones 0.1.0, 0.1.1 y 0.2.0 se retiran de GitHub Releases; sus etiquetas y el historial de git se conservan.
- La configuración y el historial anteriores se pueden copiar a `%APPDATA%\nawisimi`. Las API keys se ingresan de nuevo, porque el servicio con que se guardan también cambió de nombre.
- La 0.3.0 se publica sin paquete diferencial: no hay una versión anterior en su canal.
- Un nombre nuevo para cualquier pieza pública se busca antes en registros de marcas y en la web, no solo en registros de paquetes.

## Descartado

- **Conservar el nombre:** aunque los productos no compiten, ambos son software y el nombre es idéntico.
- **Migrar solo desde la aplicación:** dejaría el nombre anterior en el código para siempre por muy pocas instalaciones.
- **Otros nombres:** `simichaka`, `trasletra` y `artsrouni` también estaban libres; `nawisimi` describe mejor lo que hace la app (leer la pantalla y traducir).
