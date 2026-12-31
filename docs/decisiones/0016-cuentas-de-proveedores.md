# 0016. Cuentas de proveedores de IA con plantillas

Fecha: 2026-12-31 · Estado: aceptada

## Contexto

El servicio compatible con OpenAI guardaba una sola configuración. Quien prueba varios proveedores (OpenRouter, Groq, un modelo local…) tenía que reescribir la URL, el modelo, los parámetros y la API key en cada cambio, y perdía lo anterior.

## Decisión

- **Varias cuentas, una en uso.** El servicio sigue siendo uno solo, con el id `openai-compat`: el historial, el orden y la activación no cambian. La cuenta en uso decide con qué valores se crea.
- **Cada cuenta tiene un id de almacenamiento** (`openai-compat`, `openai-compat-2`…). Sus valores van en `[provider_settings.<id>]` y su clave en el Administrador de credenciales, igual que los de cualquier proveedor. La lista y la cuenta en uso van en `[provider_accounts.openai-compat]`.
- **Una configuración anterior pasa a ser la primera cuenta** y conserva el id `openai-compat`: no se mueve ningún dato ni ninguna clave.
- **Plantillas** (`openai_templates.rs`): URL, modelo y parámetros recomendados. Se copian al crear la cuenta y todo se puede editar. Cambiar una plantilla en otra versión no toca las cuentas guardadas.
- **Temperatura de las plantillas:** 0.3 en OpenRouter, Vaaya, Mistral y OpenAI, para que la traducción varíe menos. Vacía (la del servidor) en Gemini, porque Google pide no bajarla de 1.0; en Groq y Cerebras, porque su modelo razona y no se probó; y donde el modelo lo elige el usuario.
- **«Buscar modelos»** consulta `GET /models` del servidor, solo cuando el usuario lo pide: los modelos gratuitos cambian seguido y el recomendado puede dejar de existir.
- Se cambia de cuenta en Configuración y en el menú ⋯ de la tarjeta.

## Consecuencias

- Volver a un proveedor ya probado es un clic.
- Los modelos y las notas de las plantillas envejecen: se revisan al preparar cada versión.
- Una versión anterior de nawisimi ignora la lista y usa la cuenta con id `openai-compat`, si existe. Si guarda un cambio, borra la lista pero no los valores ni las claves: al volver a esta versión, las cuentas se recuperan de sus secciones, con el nombre de su plantilla.

## Descartado

- **Una tarjeta por cuenta, todas activas:** gasta el límite gratuito de todas en cada traducción y obliga a que el id del proveedor deje de ser fijo.
- **Descargar las plantillas de internet:** siempre al día, pero agrega un servidor que mantener y en el que confiar: podría cambiar la dirección a la que se envía la clave.
- **Pasar a otra cuenta al agotar el límite:** el texto iría a un proveedor que el usuario no eligió en ese momento.
