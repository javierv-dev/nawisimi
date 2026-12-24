# 0013. Arranque con Windows mediante la clave `Run` del usuario

Fecha: 2026-12-23 · Estado: aceptada

## Contexto

nawisimi trabaja desde la bandeja con atajos globales: si no está abierta, los atajos no responden. Hacía falta poder abrirla sola al encender o reiniciar el equipo.

## Decisión

- **Interruptor en Configuración › General**, desactivado por defecto: ninguna instalación cambia el arranque sin que el usuario lo pida.
- **Valor `nawisimi` en `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`** con la ruta del ejecutable. No pide permisos de administrador, aparece en el Administrador de tareas y la ruta no cambia al actualizar (Velopack reemplaza la carpeta `current` en su lugar).
- **El registro es la única fuente de verdad:** no hay una copia en `config.toml`, que quedaría desfasada si el usuario lo cambia desde el Administrador de tareas. Lo desactivado ahí (`StartupApproved\Run`) se muestra apagado; volver a activarlo en nawisimi quita ese bloqueo.
- **Cada copia solo ve y borra su propia entrada**, para que una compilación de desarrollo no apague la instalada.
- **Al desinstalar** se borra la entrada.

## Consecuencias

- Se abre al iniciar sesión, no al encender: con contraseña o PIN, después de ingresarlos. Arranca en la bandeja, sin mostrar la ventana.
- Windows puede demorar unos segundos las apps de inicio.

## Descartado

- **Acceso directo en la carpeta Inicio:** exige crear un `.lnk` por COM para el mismo resultado.
- **Tarea programada:** más piezas, y solo hace falta para arrancar con permisos de administrador.
- **Servicio de Windows:** corre fuera de la sesión del usuario y no puede mostrar ventanas.
