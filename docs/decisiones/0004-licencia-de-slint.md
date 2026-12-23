# 0004. Slint bajo su licencia Royalty-free

Fecha: 2026-12-19 · Estado: aceptada

## Contexto

nawisimi tiene licencia MIT. Slint se ofrece bajo tres licencias: GPLv3, una comercial de pago y una [Royalty-free para apps de escritorio](https://slint.dev/legal/royalty-free/) (versión 2.0). Usarlo bajo GPLv3 obligaría a distribuir el binario de nawisimi bajo GPL.

## Decisión

Usar Slint bajo la licencia Royalty-free y cumplir sus dos formas de atribución:

- la ventana "Acerca de" de la app muestra el widget `AboutSlint`;
- el README muestra la insignia "Made with Slint".

La licencia pide solo una de las dos; se cumplen ambas para no depender de una sola.

## Consecuencias

- El código de nawisimi sigue siendo MIT.
- El MVP necesita una ventana "Acerca de", accesible desde el menú de la bandeja.
- La licencia prohíbe distribuir Slint por separado y usarlo en sistemas embebidos. Ninguna de las dos cosas aplica a nawisimi.

## Descartado

- **GPLv3:** volvería GPL el binario distribuido.
- **Licencia comercial:** innecesaria para un proyecto gratuito.

## Pendiente

Confirmar si los términos se aceptan desde una cuenta de Slint. La página de la licencia menciona que la cuenta registra su aceptación.
