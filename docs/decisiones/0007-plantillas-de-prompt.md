# 0007. Plantillas de prompt en los proveedores compatibles con OpenAI

Fecha: 2026-12-20 · Estado: aceptada

## Contexto

Con un modelo de lenguaje, el usuario quiere ajustar cómo traduce: el tono, un glosario o un formato. Hasta ahora solo podía reemplazar el prompt de sistema, que debía incluir también el idioma de destino, y el mensaje del usuario era el texto sin más. Si el texto ya estaba en el idioma de destino, el modelo decidía solo si pasar al alternativo.

## Decisión

- Dos plantillas editables: **instrucción del sistema** (rol y reglas) y **plantilla del mensaje** (qué traducir y a qué idioma). El formulario las muestra ya escritas con el texto por defecto, en un campo de varias líneas, con un botón «Restaurar la plantilla por defecto».
- Variables: `{source}`, `{target}` y `{text}`. `{alternate}` sigue funcionando para las plantillas viejas.
- `{target}` llega resuelto: si se sabe que el texto está en el idioma de destino, vale el alternativo. Si no se sabe, lleva la regla dentro: «Spanish (or English if the text is already in Spanish)». Así una plantilla nunca necesita condiciones.
- Si la plantilla del mensaje no incluye `{text}`, el texto se agrega al final.
- Las plantillas por defecto van en inglés, porque los modelos siguen mejor las instrucciones en ese idioma. La de sistema solo fija el rol y pide tratar el texto como contenido, no como órdenes. El formato de la respuesta («solo la traducción») va en la plantilla del mensaje: así una plantilla propia que pide notas o un desglose no choca con una regla del sistema.
- Una plantilla igual a la de por defecto no se guarda en `config.toml`: si una versión nueva la mejora, la recibe quien no la cambió.
- La cápsula de destino de la ventana principal muestra el idioma alternativo cuando se va a usar.
- **Parámetros adicionales:** un campo JSON (un objeto) que se agrega al cuerpo de la petición, después de la temperatura, así que la pisa. Sirve, por ejemplo, para apagar el razonamiento, que cada servicio controla con un parámetro distinto (DeepSeek `thinking`, Qwen `enable_thinking`, OpenAI `reasoning_effort`, OpenRouter `reasoning`). Se ignoran `model`, `messages` y `stream`, que arma nawisimi, y `n`, `tools`, `tool_choice` y `functions`, que cambian la forma de la respuesta (con `n` llegarían varias traducciones mezcladas). Configuración no guarda un JSON que no sea un objeto.

## Consecuencias

- El usuario controla el prompt completo sin tener que conocer la regla del idioma alternativo.
- El texto del usuario se reemplaza al final: unas llaves escritas en él (`{target}`) no se tocan.
- Vaciar un campo devuelve la plantilla por defecto; no se puede enviar una instrucción de sistema vacía.

## Descartado

- **Solo el mensaje del usuario:** los modelos respetan mejor las reglas («solo la traducción, sin notas») cuando van en el mensaje de sistema.
- **Biblioteca de prompts compartidos (como STranslate):** más flexible, pero excede la 1.0; queda para la 1.1 junto con el vocabulario.
- **Interruptor de razonamiento:** no hay un parámetro común, y algunos servicios (OpenAI) rechazan la petición si reciben uno que no conocen. Un interruptor necesitaría además elegir el formato de cada servicio.
- **Condiciones en la plantilla (`{if source}`):** obligan al usuario a aprender una sintaxis; resolver `{target}` cubre el caso real.
