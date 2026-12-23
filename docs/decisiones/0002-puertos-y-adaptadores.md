# 0002. Arquitectura de puertos y adaptadores

Fecha: 2026-12-19 · Estado: aceptada

## Contexto

La app combina piezas que cambian por razones distintas: servicios web que se rompen o se agregan, APIs de Windows, la interfaz y el almacenamiento. Si se mezclan, un cambio en un servicio obliga a tocar la interfaz, y nada se puede probar sin Windows ni red.

## Decisión

- Un núcleo (`nawisimi-core`) define los tipos y los contratos (traits). No depende de Windows, la interfaz, HTTP ni SQLite.
- Cada adaptador (proveedores, plataforma, almacenamiento) es un crate que implementa esos contratos.
- Las dependencias siempre apuntan hacia el núcleo. Ningún adaptador depende de otro.
- El binario `nawisimi` crea los adaptadores y los conecta.

El detalle está en [arquitectura.md](../arquitectura.md).

## Consecuencias

- El núcleo se prueba con proveedores falsos, sin red ni Windows.
- Agregar un servicio es un archivo nuevo en un crate de proveedores.
- Hay más crates que en un proyecto plano, y algo de código de conexión en el binario.

## Descartado

- **Un solo crate:** más simple al principio, pero nada impide que la interfaz dependa de un servicio concreto o que un proveedor use APIs de Windows.
