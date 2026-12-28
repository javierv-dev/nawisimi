# 0014. Fuente y tamaño del texto

Fecha: 2026-12-27 · Estado: aceptada

## Contexto

La fuente estaba fija (`Segoe UI Variable Text`) y el único ajuste era «Tamaño de la interfaz» (decisión 0010), que agranda todo a la vez. Se quiere elegir la familia y poder agrandar solo lo que se lee.

## Decisión

- **Fuente** (`font_family` en `config.toml`; sin la clave, la predeterminada): vale para todas las ventanas. Los íconos siguen con Segoe Fluent Icons.
- **Tamaño del texto** (`text_size`, en píxeles lógicos: 12, 13, 14, 16, 18, 20 o 24; 13 por defecto): vale solo para el texto original y las traducciones, en la ventana principal y en el historial. Se suma a «Tamaño de la interfaz».
- **Lista de fuentes:** las familias de la colección del sistema de DirectWrite, la misma que usa Slint 1.19.1 para buscarlas (crate `fontique`), con su nombre en inglés para que no dependa del idioma de Windows. Se quitan las que no tienen las letras «a» y «ñ»: son de símbolos, de íconos o de otros alfabetos sin letras latinas.
- La lista se lee una vez por ejecución, al abrir Configuración: no demora el arranque, y Slint tampoco ve las fuentes que se instalan con la app abierta.

## Consecuencias

- Las tarjetas y la caja de entrada conservan su alto: con letra grande se ve menos texto a la vez y el resto se desplaza.
- Una fuente muy ancha puede recortar alguna etiqueta de un control de tamaño fijo.
- Si se desinstala la fuente elegida, Slint usa una de respaldo y Configuración muestra «Predeterminada».

## Descartado

- **Tamaño para todos los textos:** obligaría a rehacer las medidas fijas de todas las ventanas y se superpone con «Tamaño de la interfaz».
- **Lista corta de fuentes conocidas:** no deja usar las que instaló el usuario.
- **`EnumFontFamiliesEx` (GDI):** agrupa y recorta los nombres de otra manera, y Slint no encontraría algunas.
