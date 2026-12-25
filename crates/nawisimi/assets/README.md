# Íconos de nawisimi

- `nawisimi.ico`: ícono del ejecutable. Lo incrusta `build.rs` (con `winresource`) y se lo pasa a `vpk pack --icon` en el flujo de publicación. Trae 16, 20, 24, 32, 40, 48, 64, 128 y 256 px (el de 256 va como PNG; el resto como BMP 32-bit BGRA).
- `nawisimi.png`: el mismo ícono a 512 px, para el README y la ventana «Acerca de» (`about-window.slint`, 44×44 lógicos).
- `../ui/icons/logo.png`: versión de 44 px para la barra superior de `main-window.slint` (22×22 lógicos, nítida hasta escala 200 %).
- `../ui/icons/tray.png`: versión de 32 px para la bandeja del sistema y el ícono de las ventanas.

## Diseño actual y cómo se generó

El diseño elegido es la variante `14c Oliva (文 amplio)`: baldosa verde oliva `#2D3A29` con borde fino `#4C6144` (para distinguirse sobre la barra de tareas oscura de Windows 11), tarjeta trasera marfil `#FAFAF5`, tarjeta delantera lima suave `#D9F99D` y círculo central marfil con el carácter chino «文» en `Microsoft YaHei Bold` (`msyhbd.ttc`, `#2D3A29`).

Se dibuja por código con Python y Pillow sobre un lienzo de 2048×2048 (supersampling 2× sobre una cuadrícula lógica de 1024) y se reduce por promedio de área (`BOX`) para evitar halos oscuros:

- **16, 20 y 24 px:** variante simplificada (tarjetas y «文» más grandes, sin líneas interiores) para mantener legibilidad en la bandeja y el Explorador.
- **32 y 44 px (`tray.png`, `logo.png` y el frame de 32 px del `.ico`):** variante con tarjetas ampliadas y líneas más gruesas.
- **40 px o más y 512 px:** diseño completo con líneas desplazadas hacia la derecha en la hoja lima para dejar aire uniforme respecto al anillo del círculo.

El script generador no se guarda en el repositorio; si se cambia el ícono, hay que repetir el proceso y reemplazar estos cuatro archivos.
