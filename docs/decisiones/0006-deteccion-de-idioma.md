# 0006. Detección de idioma con whichlang

Fecha: 2026-12-20 · Estado: aceptada

## Contexto

La app necesita saber en qué idioma está el texto, sin conexión: para elegir la voz, para decidir si traduce al idioma de destino o al alternativo, y para avisarle al servicio de qué idioma parte. En un traductor se seleccionan frases cortas todo el tiempo, que es donde los detectores más fallan. Y nawisimi busca ser liviano.

## Decisión

- Detectar con **whichlang** (16 idiomas, sin dependencias).
- Completar con reglas por escritura los idiomas de `Lang` que whichlang no conoce: tailandés por su alfabeto, ucraniano por las letras cirílicas que el ruso no usa (і, ї, є, ґ) y polaco por las suyas (ł, ą, ę, ś, ź, ż, ć, ń).
- El chino simplificado o tradicional se decide contando caracteres propios de cada escritura.
- Con menos de tres letras latinas no se adivina (whichlang siempre elige un idioma, incluso para "ok").

Medido con 28 frases cortas de 10 idiomas:

| | Aciertos | Tamaño agregado al ejecutable |
| --- | --- | --- |
| whichlang | 27/28 | < 1 MB |
| lingua (20 idiomas) | 19/20 en otra muestra parecida | +79 MB |
| lingua (11 idiomas latinos) | — | +50 MB |
| whatlang | 15/28 | < 1 MB |

`nawisimi.exe` queda en 20 MB; con lingua pesaba 100 MB.

## Consecuencias

- El indonesio no se detecta: sale como otro idioma. El usuario puede elegir el idioma de origen a mano, y los modelos de lenguaje lo corrigen solos (la detección solo orienta).
- whichlang no da un grado de confianza: con textos ambiguos devuelve su mejor apuesta.
- Detectar tarda microsegundos y no carga modelos, así que puede correr en el hilo de la interfaz.

## Descartado

- **lingua:** igual de preciso en frases cortas, pero sus modelos se incrustan en el ejecutable (unos 4,5 MB por idioma) y el modo de baja precisión no los reduce.
- **whatlang:** liviano, pero falla en casi la mitad de las frases cortas (francés, alemán, ruso, portugués).
