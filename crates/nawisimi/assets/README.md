# Íconos de nawisimi

- `nawisimi.ico`: ícono del ejecutable. Lo incrusta `build.rs` (con `winresource`) y se lo pasa a `vpk pack --icon` en el flujo de publicación. Trae 16, 20, 24, 32, 40, 48, 64, 128 y 256 px (el de 256 va como PNG).
- `nawisimi.png`: el mismo ícono a 512 px, para el README o ventanas.
- `../ui/icons/tray.png`: versión de 32 px para la bandeja y para el ícono de las ventanas.

## Cómo se generaron

La imagen base es la variante 6b elegida por el usuario: baldosa azul `#2563eb` con un globo de diálogo blanco, un pliegue azul claro `#93c5fd` y una «T» azul. Se rehízo la máscara de la baldosa (esquinas redondeadas con borde suave sobre transparente), se recortó con un margen de 32 px sobre 1024 y se movió la «T» unos píxeles hacia el centro óptico del globo (el pliegue le quita peso arriba a la derecha).

- **16, 20, 24 y 32 px:** se dibujaron por código con la misma paleta, no son la imagen reducida. El globo es más grande y la «T» más gruesa, con bordes sobre la cuadrícula de píxeles para que se vea nítida. Sin pliegue en 16, 20 y 24; mínimo en 32.
- **40 px o más:** la imagen base reducida por promedio de área (`BOX`). `LANCZOS` dejaba un halo oscuro alrededor de la «T» y del globo.

Los scripts de Python con Pillow no se guardan en el repositorio: dependen de la imagen original. Para cambiar el ícono hay que repetir el proceso con otra imagen base.
