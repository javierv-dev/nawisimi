use std::sync::Arc;

use crate::ProviderError;
use crate::settings_schema::{SettingsSchema, SettingsValues};

/// Lo que la app sabe de un proveedor sin crearlo. Con el esquema arma el formulario de
/// configuración (aunque el proveedor todavía no tenga los datos que necesita) y con `build` lo crea
/// a partir de los valores guardados. `P` es el trait: `dyn TranslateProvider`, `dyn OcrProvider`…
pub struct ProviderDescriptor<P: ?Sized> {
    /// Estable y en kebab-case (`openai-compat`): es la clave en el `config.toml` y en el
    /// Administrador de credenciales, así que no se renombra.
    pub id: &'static str,
    pub display_name: &'static str,
    pub settings_schema: fn() -> SettingsSchema,
    /// Falla con `ProviderError::Config` si faltan datos o son inválidos.
    pub build: fn(&SettingsValues) -> Result<Arc<P>, ProviderError>,
}

// A mano: el derive exigiría `P: Clone`, que un trait object no cumple.
impl<P: ?Sized> Clone for ProviderDescriptor<P> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<P: ?Sized> Copy for ProviderDescriptor<P> {}

impl<P: ?Sized> std::fmt::Debug for ProviderDescriptor<P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderDescriptor")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl<P: ?Sized> ProviderDescriptor<P> {
    /// Los valores con los defectos del esquema aplicados, listos para `build`.
    pub fn values_with_defaults(
        &self,
        values: impl IntoIterator<Item = (String, crate::settings_schema::SettingValue)>,
    ) -> SettingsValues {
        SettingsValues::with_defaults(&(self.settings_schema)(), values)
    }
}
