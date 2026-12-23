# 0010. Tamaño de la interfaz

Fecha: 2026-12-21 · Estado: aceptada

## Contexto

En Windows al 100 % el texto y las ventanas de nawisimi se ven chicos. Se quiere un ajuste «Tamaño de la interfaz» (Configuración › General) con 100 %, 115 %, 125 % y 150 %, con 115 % por defecto. Debe agrandar todo a la vez (texto, controles y ventanas) **encima** de la escala que Windows da a cada monitor, sin perder esa escala por monitor.

Slint convierte píxeles lógicos (los de los `.slint`) en físicos con un solo factor por ventana. El backend winit lo toma de Windows al crear la ventana nativa y cuando ésta cambia de monitor. El ajuste consiste en darle a Slint `escala de Windows × porcentaje`.

## Decisión

- **Valor:** `ui_scale` en `config.toml`, un entero en porcentaje (100, 115, 125 o 150). Cualquier otro valor vuelve a 115 con un aviso en el log. Con 100 la escala es exactamente la de Windows.
- **Mecanismo:** cada ventana recibe `Window::dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: escala de Windows × porcentaje })`. El código está en `views/scale.rs` y `views/mod.rs`. La escala de Windows se lee de la ventana nativa (`winit::Window::scale_factor`), así que cada monitor conserva la suya.
- **Cuándo se aplica:**
  1. *Al crear la ventana nativa:* winit la crea con la escala de Windows sola y se la da a Slint directamente, sin pasar por el filtro de eventos (`ensure_window`). `views::apply_scale` la corrige en la primera vuelta del bucle (después de `show`, cuando la ventana nativa ya existe) y cambia el tamaño de la ventana en la misma proporción.
  2. *Al cambiar de monitor o de escala de Windows:* winit avisa con `ScaleFactorChanged`. El filtro de eventos de cada ventana (`on_winit_window_event`) lo atiende, entrega la escala multiplicada y responde `PreventDefault` para que Slint no lo lea otra vez y pise el porcentaje. El cambio de tamaño de la ventana lo hace winit: multiplica el tamaño en píxeles por la escala de Windows nueva y la divide por la anterior (la de Windows, no la de Slint). Como el porcentaje ya está en esos píxeles, el tamaño lógico de Slint también se conserva. Llega a Slint como un `Resized`.
  3. *Al guardar un porcentaje nuevo:* `views::scale_changed` aplica la escala a todas las ventanas abiertas, igual que el idioma de la interfaz. Las que se abran después nacen con ella.
- **Ventanas incluidas:** principal, configuración, historial y «Acerca de». **La capa del OCR queda fuera:** debe cubrir el monitor exacto y recorta la región con la proporción foto/ventana; con la escala de Windows sola no cambia nada de lo que ya funcionaba. Su aviso de instrucciones se queda con el tamaño de antes.
- **Ventana principal:** `place_centered` calcula el tamaño y el máximo de alto con la escala efectiva (monitor del cursor × porcentaje) y se llama también al cambiar el porcentaje, así que se recentra con el alto que corresponde. Con un cambio de escala de Windows, el aviso de winit llega después de lo que haya pedido `place_centered` (winit lo guarda mientras el manejador está ocupado, `event_loop/runner.rs`, `should_buffer`): el filtro borra el tamaño pedido y, al terminar winit, un temporizador lo vuelve a fijar con la escala nueva si la ventana está visible. Pide el tamaño en píxeles con `scale::FixedSize`, que vuelve a pedirlo si Slint lo cambia (ver Consecuencias). La primera vez también lo pide antes de mostrar la ventana, en vez de dejar que Slint la dimensione con sus restricciones.
- **Ventanas secundarias:** al agrandarse se recortan al área de trabajo del monitor y, si ya estaban abiertas, se mueven solo lo necesario para que quepan. Con la ventana ya abierta cuenta el monitor donde está (`MonitorFromWindow`); al abrirla, el del cursor, que es adonde se centra, y se centra con su tamaño lógico por la escala de ese monitor. Una ventana maximizada o a pantalla completa conserva su tamaño: solo cambia la escala.
- **Límites de tamaño nativos:** al cambiar la escala de una ventana secundaria se alterna `Theme.constraints-refresh` (0 o 0,001 px, sumado a su ancho preferido) para que Slint recalcule el mínimo que Windows aplica al arrastrar los bordes. La ventana principal no lo necesita: no se redimensiona a mano.

## Comprobado en el código de Slint 1.19.1

Archivos de `i-slint-backend-winit` y `i-slint-core` 1.19.1:

- `winitwindowadapter.rs`, `overriding_scale_factor`, `ensure_window` y `dispatch_winit_window_event`: `overriding_scale_factor` lee `SLINT_SCALE_FACTOR` una sola vez (`OnceLock`) y `ensure_window` lo usa **en vez de** la escala de Windows; el manejador de `ScaleFactorChanged` consulta el entorno en cada aviso (`std::env::var`) y, si la variable existe, lo ignora. Reemplaza, no multiplica. **No es compatible con este ajuste:** con la variable definida Slint convierte los tamaños con su valor y nawisimi con `escala de Windows × porcentaje`. No usarla junto con `ui_scale`.
- `winitwindowadapter.rs`, `ensure_window`: al crear la ventana nativa envía `ScaleFactorChanged` con `winit_window.scale_factor()` directamente a la ventana de Slint; el filtro de eventos no lo ve.
- `winitwindowadapter.rs`, `dispatch_winit_window_event`: el filtro de `on_winit_window_event` corre antes que Slint y `PreventDefault` evita su manejo; el de `ScaleFactorChanged` solo reenvía la escala (no cambia el tamaño: de eso se encarga winit en `WM_DPICHANGED`, `winit-0.30.13/…/windows/event_loop.rs`).
- `i-slint-core/window.rs`, `set_scale_factor`, y `i-slint-renderer-software/lib.rs`: la escala es una propiedad y el renderizador por software la lee en cada cuadro, así que cambiarla con la ventana abierta funciona.
- `winitwindowadapter.rs`, `resize_window`, `update_window_properties` y `adjust_window_size_to_satisfy_constraints`: los tamaños **lógicos** que Slint le pide a winit se convierten con la escala de Windows de winit, y solo con `SLINT_SCALE_FACTOR` se convierten antes con la de Slint (`size_for_winit`). Con un porcentaje distinto de 100 esas conversiones quedan mal. Lo mismo pasa con la posición de la ventana del IME (`input_method_request`).

## Probado con una maqueta (sin ver las ventanas)

Una maqueta aparte (ventanas ocultas y fuera de pantalla, sin ejecutar nawisimi) con el backend winit y el renderizador por software, en un monitor a 125 %:

- La escala se pone bien al crear la ventana y al cambiar el porcentaje (100, 115, 125 y 150), en las dos direcciones, y el tamaño en píxeles de una ventana redimensionable queda en `tamaño lógico × escala` (±1 px por redondeo).
- Los límites de tamaño de winit **no recortan** los tamaños que pide el programa (sí valen cuando el usuario arrastra los bordes, que no se probó).
- Con una ventana de tamaño fijo (como la principal) y una escala que deja resto (460 px × 1,4375 = 661,25), cada cambio de alto hacía que Slint pidiera un tamaño lógico y winit lo convirtiera con 125 %: la ventana quedaba de 576 × 500 píxeles en vez de 661 × 575. Con `FixedSize` quedó siempre en el tamaño pedido, también con 115 %, 125 % y 150 %.
- Un `WM_DPICHANGED` simulado (144 ppp y de vuelta a 120) deja la escala en `escala de Windows × porcentaje` y la ventana en el tamaño lógico de antes.
- Con el aviso de DPI enviado dentro de un callback de Slint, como hace `place_centered` al pasar la ventana a otro monitor, winit lo entrega a Slint después de que se fijó el tamaño. Si el filtro solo borraba el tamaño pedido, el siguiente recálculo de restricciones dejaba la ventana principal en 690 × 602 y 576 × 376 píxeles en vez de 794 × 690 y 661 × 431. Con el tamaño vuelto a fijar al terminar winit quedó siempre en el correcto.

## Consecuencias

- **No comprobado:** el aspecto real, el parpadeo al cambiar de tamaño, el cambio de monitor real con distinto ppp y las ventanas maximizadas (solo cambia la escala y se avisa su tamaño lógico a Slint; probarlo en la maqueta habría puesto una ventana maximizada a la vista). Hay que probarlo a mano: varios monitores con distinto ppp, cambios de porcentaje con la ventana principal abierta, una ventana secundaria maximizada y el OCR.
- Depende de detalles internos del backend winit de Slint 1.19.1 (los de arriba). Al subir Slint hay que revisar que `ensure_window` siga enviando la escala por su cuenta y que las conversiones de tamaño lógico sigan igual; si Slint agrega un multiplicador de escala propio, esta decisión se reemplaza por usarlo.
- La ventana principal depende de `FixedSize`: es un remiendo sobre cómo Slint pide tamaños lógicos a winit.
- La posición de la ventana de candidatos del IME (por ejemplo, al escribir en japonés) se calcula con la escala de Windows sola y queda corrida por la proporción del porcentaje. Slint no tiene forma de corregirlo sin `SLINT_SCALE_FACTOR`.
- Una ventana secundaria que está en su tamaño mínimo (o por debajo) cuando cambia la escala se vuelve a dimensionar con esa misma conversión y puede quedar más chica que el mínimo: en la maqueta pasó con una ventana por debajo del mínimo. No hay forma de evitarlo desde fuera de Slint y es un caso raro.
- Tras guardar un porcentaje nuevo, las ventanas secundarias abiertas pueden cambiar ±1 px respecto del tamaño ideal por el redondeo.
- Con la ventana principal oculta, un cambio de escala de Windows no la dimensiona: lo hace `place_centered` al mostrarla.

## Descartado

- **`SLINT_SCALE_FACTOR`:** reemplaza la escala de Windows y vale para todo el proceso desde el arranque: se pierde el ajuste por monitor y no se puede cambiar con la app abierta.
- **Escala propia en el tema (`Theme.scale`):** habría que multiplicar cada `px` de los `.slint` y los widgets estándar (ComboBox, Switch, LineEdit, ScrollView, TextEdit) tienen medidas fijas del estilo Fluent que no se pueden escalar: el resultado no sería uniforme.
- **Que Windows agrande la ventana (DPI virtualizado):** deja el texto borroso.
- **Engañar a winit con un `WM_DPICHANGED` de ppp falso** para que su escala sea la efectiva: frágil, y cada cambio de monitor real habría que volver a falsearlo.
- **Parchar una copia propia de `i-slint-backend-winit`:** corregiría las conversiones de tamaño de raíz, pero obliga a mantener un fork de un crate de terceros con cada versión de Slint. Se reconsidera si `FixedSize` o los límites de tamaño dan problemas.
- **Confiar en Slint para el tamaño de la ventana principal:** se midió que falla con escalas que dejan resto (ver arriba).
