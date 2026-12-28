use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use nawisimi_platform_windows::capture::{self, Capture};
use nawisimi_platform_windows::popup;
use slint::{
    ComponentHandle, Image, PhysicalPosition, PhysicalSize, Rgba8Pixel, SharedPixelBuffer, Timer,
};

use crate::CaptureOverlay;

/// Capa a pantalla completa para elegir la región del OCR.
pub struct CaptureOverlayView {
    ui: CaptureOverlay,
    hwnd: Cell<Option<isize>>,
    /// Foto del monitor mientras la capa está abierta; se suelta al cerrarla. Con las dos imágenes de
    /// Slint (clara y oscurecida), son ~24 MB a 1080p mientras dura la captura.
    capture: RefCell<Option<Capture>>,
}

impl CaptureOverlayView {
    /// `on_region` recibe la región recortada, en píxeles reales de la pantalla.
    pub fn new(on_region: impl Fn(Capture) + 'static) -> Result<Rc<Self>, slint::PlatformError> {
        let view = Rc::new(Self {
            ui: CaptureOverlay::new()?,
            hwnd: Cell::new(None),
            capture: RefCell::new(None),
        });

        let weak = Rc::downgrade(&view);
        view.ui
            .on_cancelled(move || with_view(&weak, |view| view.close()));

        let weak = Rc::downgrade(&view);
        view.ui.on_region_selected(move |x, y, width, height| {
            with_view(&weak, |view| {
                let region = view.crop(x, y, width, height);
                view.close();
                if let Some(region) = region {
                    on_region(region);
                }
            });
        });

        Ok(view)
    }

    /// Fotografía el monitor del cursor y lo cubre con la capa.
    pub fn open(self: &Rc<Self>) {
        let Some(monitor) = popup::cursor_monitor() else {
            return;
        };
        let image = match capture::capture_rect(monitor.bounds) {
            Ok(image) => image,
            Err(error) => {
                tracing::error!("no se pudo capturar la pantalla: {error}");
                return;
            }
        };
        let (clear, dimmed) = image.to_rgba_with_dimmed();
        let to_image = |pixels: &[u8]| {
            Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                pixels,
                image.width,
                image.height,
            ))
        };
        self.ui.set_screenshot(to_image(&clear));
        self.ui.set_dimmed(to_image(&dimmed));
        super::apply_content_theme(&self.ui);
        self.ui.invoke_reset();
        let window = self.ui.window();
        window.set_position(PhysicalPosition::new(
            monitor.bounds.left,
            monitor.bounds.top,
        ));
        window.set_size(PhysicalSize::new(image.width, image.height));
        *self.capture.borrow_mut() = Some(image);

        if let Some(hwnd) = self.hwnd.get() {
            popup::show(hwnd, true);
            return;
        }
        if let Err(error) = self.ui.show() {
            tracing::error!("no se pudo mostrar la capa de captura: {error}");
            return;
        }
        // El HWND existe recién en la siguiente vuelta del event loop (como en MainWindowView).
        let weak = Rc::downgrade(self);
        Timer::single_shot(Duration::ZERO, move || {
            with_view(&weak, |view| {
                if let Some(hwnd) = super::read_hwnd(view.ui.window()) {
                    view.hwnd.set(Some(hwnd));
                    popup::show(hwnd, true);
                }
            });
        });
    }

    /// Pasa la región de píxeles lógicos de la capa a píxeles de la foto. Usa la proporción entre
    /// ambos tamaños, así no depende de qué escala crea Windows que tiene la ventana.
    fn crop(&self, x: f32, y: f32, width: f32, height: f32) -> Option<Capture> {
        let capture = self.capture.borrow();
        let capture = capture.as_ref()?;
        let window = self.ui.window();
        let logical_width = window.size().to_logical(window.scale_factor()).width;
        if logical_width <= 0.0 {
            return None;
        }
        let ratio = capture.width as f32 / logical_width;
        let scaled = |value: f32| (value * ratio).round() as i32;
        capture.crop(scaled(x), scaled(y), scaled(width), scaled(height))
    }

    fn close(&self) {
        if let Some(hwnd) = self.hwnd.get() {
            popup::hide(hwnd);
        }
        self.capture.borrow_mut().take();
        self.ui.set_screenshot(Image::default());
        self.ui.set_dimmed(Image::default());
    }
}

fn with_view(weak: &Weak<CaptureOverlayView>, action: impl FnOnce(&Rc<CaptureOverlayView>)) {
    if let Some(view) = weak.upgrade() {
        action(&view);
    }
}
