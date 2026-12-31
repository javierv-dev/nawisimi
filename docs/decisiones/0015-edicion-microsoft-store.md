# 0015. Edición para Microsoft Store, instalable con Winget

Fecha: 2026-12-30 · Estado: aceptada

Reemplaza el descarte de «MSIX o Microsoft Store» de la [decisión 0009](0009-actualizaciones-con-velopack.md). El resto de la 0009 sigue vigente para la edición de GitHub.

## Contexto

Se busca instalar nawisimi con un comando. El instalador de GitHub no tiene firma: SmartScreen advierte al ejecutarlo, y hay indicios sin confirmar de que la validación de Winget falla con instaladores sin firma ([winget-pkgs 503588](https://github.com/microsoft/winget-pkgs/issues/503588)).

La Store firma gratis los paquetes MSIX (el formato de instalación moderno de Windows), la cuenta individual ya no cuesta y Winget también instala desde ella (`-s msstore`).

## Decisión

- **Dos ediciones del mismo código.** La de GitHub sigue igual. La de la Store se compila con `--no-default-features`, sin Google web, Microsoft Edge ni la voz de Edge.
- **Por qué sin esos servicios:** la [política 10.1.6](https://learn.microsoft.com/en-us/windows/apps/publish/store-policies) exige permiso expreso de cada servicio de terceros, y esos no tienen API oficial.
- **Paquete MSIX de confianza total** (`runFullTrust`): los atajos globales, leer la selección y capturar la pantalla no funcionan dentro del contenedor de una app restringida.
- **Lo que depende del paquete se decide al ejecutar**, según si el proceso tiene identidad de paquete: arranque con Windows por `StartupTask` y actualizaciones a cargo de la Store.
- **Versión del paquete:** la de `Cargo.toml` con 1 sumado al primer número y un 0 al final (0.4.4 → 1.4.4.0; 1.0.0 → 2.0.0.0). La Store no admite que empiece por 0 y reserva el cuarto número. La app muestra su versión real.

## Consecuencias

- Instalación sin avisos de SmartScreen y sin pagar un certificado.
- La edición de la Store no traduce hasta configurar una API key.
- Con las dos ediciones en el mismo equipo, la de la Store usa la configuración y el historial que ya existan. Al guardar en ella la configuración general, la voz de Edge pasa a la de Windows también en la de GitHub.
- Hay que compilar y probar dos ediciones, y Microsoft revisa cada versión.
- Desinstalar la edición de la Store borra la configuración y el historial que creó: Windows guarda en una carpeta privada del paquete los archivos nuevos de `AppData`.

## Descartado

- **Azure Artifact Signing:** para personas, solo en EE. UU. y Canadá.
- **Certum Open Source** (49 € al año): sirve, pero SmartScreen avisa hasta que la app gane reputación. Es el plan alternativo si la Store no resulta viable.
- **SignPath Foundation** (gratis): excluye componentes con doble licencia comercial, como Slint, y pide reputación comprobable.
- **Certificados OV y EV:** más caros y, desde 2024, EV tampoco evita SmartScreen.
- **Catálogo comunitario de Winget con el instalador sin firma:** por el riesgo descrito arriba.
- **Scoop:** el repositorio oficial pide unas 100 estrellas; con uno propio queda para después.
- **Chocolatey:** una persona revisa cada versión de los paquetes que no son de confianza; mucho mantenimiento.
