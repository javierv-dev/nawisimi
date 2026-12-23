//! API keys. Van al Administrador de credenciales de Windows y nunca al `config.toml` ni a los logs.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Mutex, MutexGuard, PoisonError};

use nawisimi_core::settings_schema::{FieldKind, SettingValue, SettingsSchema, SettingsValues};

use crate::StorageError;
use crate::config::{AppConfig, ConfigValue, ConfigWarning};

/// Servicio con el que Nawisimi registra sus credenciales en el Administrador de credenciales.
const SERVICE: &str = "nawisimi";

/// Dónde se guardan los secretos de los proveedores, identificados por proveedor y clave
/// (`"deepl"`, `"api_key"`). Es síncrono, como el resto de este crate.
pub trait SecretStore: Send + Sync {
    /// `Ok(None)` si el secreto no existe.
    fn get(&self, provider_id: &str, key: &str) -> Result<Option<String>, StorageError>;
    fn set(&self, provider_id: &str, key: &str, value: &str) -> Result<(), StorageError>;
    /// Borrar algo que no existe no es un error.
    fn delete(&self, provider_id: &str, key: &str) -> Result<(), StorageError>;
}

/// Administrador de credenciales de Windows, mediante `keyring`.
///
/// Cada secreto es una credencial genérica con el servicio `nawisimi` y el usuario
/// `"{provider_id}/{key}"`. Con la feature `v1` de keyring 4 (la de por defecto), el almacén de
/// Windows se registra solo en el primer `Entry::new`.
pub struct CredentialManager {
    service: String,
}

impl CredentialManager {
    pub fn new() -> Self {
        Self::with_service(SERVICE)
    }

    /// Solo para pruebas: un servicio distinto evita tocar las credenciales reales del usuario.
    pub fn with_service(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }

    fn entry(&self, provider_id: &str, key: &str) -> Result<keyring::Entry, StorageError> {
        Ok(keyring::Entry::new(
            &self.service,
            &format!("{provider_id}/{key}"),
        )?)
    }
}

impl Default for CredentialManager {
    fn default() -> Self {
        Self::new()
    }
}

/// Sin valores: solo el servicio.
impl fmt::Debug for CredentialManager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CredentialManager")
            .field("service", &self.service)
            .finish_non_exhaustive()
    }
}

impl SecretStore for CredentialManager {
    fn get(&self, provider_id: &str, key: &str) -> Result<Option<String>, StorageError> {
        match self.entry(provider_id, key)?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn set(&self, provider_id: &str, key: &str, value: &str) -> Result<(), StorageError> {
        Ok(self.entry(provider_id, key)?.set_password(value)?)
    }

    fn delete(&self, provider_id: &str, key: &str) -> Result<(), StorageError> {
        match self.entry(provider_id, key)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }
}

/// Almacén en memoria, para pruebas (y para correr la app sin tocar el sistema).
#[derive(Default)]
pub struct MemorySecretStore {
    secrets: Mutex<BTreeMap<(String, String), String>>,
}

impl MemorySecretStore {
    pub fn new() -> Self {
        Self::default()
    }

    // Un pánico en otro hilo no vuelve inútil el almacén: el mapa sigue siendo válido.
    fn lock(&self) -> MutexGuard<'_, BTreeMap<(String, String), String>> {
        self.secrets.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn len(&self) -> usize {
        self.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }
}

/// Sin valores: solo cuántos secretos hay.
impl fmt::Debug for MemorySecretStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MemorySecretStore")
            .field("secrets", &self.len())
            .finish()
    }
}

impl SecretStore for MemorySecretStore {
    fn get(&self, provider_id: &str, key: &str) -> Result<Option<String>, StorageError> {
        Ok(self
            .lock()
            .get(&(provider_id.to_owned(), key.to_owned()))
            .cloned())
    }

    fn set(&self, provider_id: &str, key: &str, value: &str) -> Result<(), StorageError> {
        self.lock()
            .insert((provider_id.to_owned(), key.to_owned()), value.to_owned());
        Ok(())
    }

    fn delete(&self, provider_id: &str, key: &str) -> Result<(), StorageError> {
        self.lock()
            .remove(&(provider_id.to_owned(), key.to_owned()));
        Ok(())
    }
}

/// ¿El valor tiene la forma que pide el campo? Un `config.toml` editado a mano podría traer un
/// texto donde va un número, una opción que no existe o un número fuera de rango; en esos casos
/// se ignora y manda el valor por defecto.
fn fits(kind: &FieldKind, value: &SettingValue) -> bool {
    match (kind, value) {
        (
            FieldKind::Text { .. }
            | FieldKind::Url { .. }
            | FieldKind::Secret
            | FieldKind::Template { .. }
            | FieldKind::Json { .. },
            SettingValue::Text(_),
        )
        | (FieldKind::Toggle { .. }, SettingValue::Toggle(_)) => true,
        (FieldKind::Select { options, .. }, SettingValue::Text(text)) => options.contains(text),
        // `contains` es falso para NaN: un `nan` escrito a mano tampoco pasa.
        (FieldKind::Number { min, max, .. }, SettingValue::Number(number)) => {
            (*min..=*max).contains(number)
        }
        _ => false,
    }
}

/// Arma los valores completos de un proveedor: defectos del esquema, valores del `config.toml` y
/// secretos del almacén. Solo se leen las claves que el esquema declara.
///
/// Un campo `Secret` que aparezca en el TOML se ignora: ahí nunca debe haber secretos. Los valores
/// con forma inválida se descartan sin avisar; para saber cuáles, usar
/// [`load_settings_with_warnings`].
pub fn load_settings(
    schema: &SettingsSchema,
    provider_id: &str,
    config: &AppConfig,
    store: &dyn SecretStore,
) -> Result<SettingsValues, StorageError> {
    load_settings_with_warnings(schema, provider_id, config, store).map(|(values, _)| values)
}

/// Igual que [`load_settings`], pero devuelve también un aviso por cada valor del `config.toml`
/// que no tiene la forma que pide el esquema y se reemplazó por el de por defecto. El aviso nombra
/// la clave (`provider_settings.deepl.english_variant`) y nunca el valor.
pub fn load_settings_with_warnings(
    schema: &SettingsSchema,
    provider_id: &str,
    config: &AppConfig,
    store: &dyn SecretStore,
) -> Result<(SettingsValues, Vec<ConfigWarning>), StorageError> {
    let saved = config.provider_settings.get(provider_id);
    let mut entries: Vec<(String, SettingValue)> = Vec::new();
    let mut warnings = Vec::new();
    for field in &schema.fields {
        if field.kind == FieldKind::Secret {
            if let Some(secret) = store.get(provider_id, field.key)? {
                entries.push((field.key.to_owned(), SettingValue::Text(secret)));
            }
        } else if let Some(value) = saved.and_then(|values| values.get(field.key)) {
            let value = value.to_setting();
            if fits(&field.kind, &value) {
                entries.push((field.key.to_owned(), value));
            } else {
                warnings.push(ConfigWarning {
                    key: format!("provider_settings.{provider_id}.{}", field.key),
                    message: "el valor no es válido para este campo; se usa el de por defecto"
                        .to_owned(),
                });
            }
        }
    }
    Ok((SettingsValues::with_defaults(schema, entries), warnings))
}

/// Guarda los valores de un proveedor: los secretos al almacén y el resto a `config`, que el
/// llamador guarda después con `config::save`. Reemplaza lo que hubiera de ese proveedor.
///
/// - **Secretos:** uno ausente o en blanco conserva el que ya está guardado. Un formulario que no
///   muestra la key guardada devuelve el campo vacío, y eso no debe borrarla. Para borrar una
///   credencial a propósito, usar [`clear_secret`]. Los secretos se escriben primero: si el
///   almacén falla, `config` queda sin cambios.
/// - **TOML:** no se escriben los valores iguales al de por defecto del esquema ni los textos en
///   blanco. Así una versión nueva puede cambiar los defectos y los usuarios que no tocaron el
///   campo los reciben.
///
/// La app debe mantener un único `AppConfig` compartido: esta función cambia el que recibe y
/// `config::save` escribe el archivo completo, así que una copia vieja guardada después pisaría
/// los cambios de las demás.
pub fn save_settings(
    schema: &SettingsSchema,
    provider_id: &str,
    values: &SettingsValues,
    config: &mut AppConfig,
    store: &dyn SecretStore,
) -> Result<(), StorageError> {
    let (plain, secrets) = values.split_secrets(schema);

    // Se validan todos antes de escribir ninguno, para no dejar el almacén a medias.
    for (key, value) in &secrets {
        if !matches!(value, SettingValue::Text(_)) {
            return Err(StorageError::InvalidValue {
                key: (*key).to_owned(),
                reason: "un secreto debe ser texto",
            });
        }
    }
    for field in schema.fields.iter().filter(|f| f.kind == FieldKind::Secret) {
        if let Some(secret) = values.text(field.key) {
            store.set(provider_id, field.key, secret)?;
        }
    }

    // Solo las claves del esquema: `split_secrets` deja pasar las desconocidas como no secretas
    // y una clave desconocida podría ser un secreto de una versión distinta del proveedor.
    let section: BTreeMap<String, ConfigValue> = plain
        .into_iter()
        .filter_map(|(key, value)| {
            let field = schema.fields.iter().find(|field| field.key == key)?;
            let is_blank = matches!(value, SettingValue::Text(text) if text.trim().is_empty());
            let is_default = field.kind.default_value().as_ref() == Some(value);
            (!is_blank && !is_default).then(|| (key.to_owned(), ConfigValue::from_setting(value)))
        })
        .collect();
    if section.is_empty() {
        config.provider_settings.remove(provider_id);
    } else {
        config
            .provider_settings
            .insert(provider_id.to_owned(), section);
    }
    Ok(())
}

/// Borra una credencial del almacén (por ejemplo, cuando el usuario pulsa «Quitar key»). Borrar
/// algo que no existe no es un error.
pub fn clear_secret(
    store: &dyn SecretStore,
    provider_id: &str,
    key: &str,
) -> Result<(), StorageError> {
    store.delete(provider_id, key)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use nawisimi_core::settings_schema::SettingsField;

    use super::*;

    fn schema() -> SettingsSchema {
        SettingsSchema {
            fields: vec![
                SettingsField {
                    key: "base_url",
                    label: "Base URL",
                    kind: FieldKind::Url {
                        default: Some("https://api.example.com".into()),
                    },
                    required: true,
                },
                SettingsField {
                    key: "api_key",
                    label: "API key",
                    kind: FieldKind::Secret,
                    required: true,
                },
                SettingsField {
                    key: "temperature",
                    label: "Temperature",
                    kind: FieldKind::Number {
                        min: 0.0,
                        max: 2.0,
                        default: 0.3,
                    },
                    required: false,
                },
                SettingsField {
                    key: "stream",
                    label: "Stream",
                    kind: FieldKind::Toggle { default: true },
                    required: false,
                },
                SettingsField {
                    key: "variant",
                    label: "Variant",
                    kind: FieldKind::Select {
                        options: vec!["American".into(), "British".into()],
                        default: 0,
                    },
                    required: false,
                },
                SettingsField {
                    key: "system_prompt",
                    label: "System prompt",
                    kind: FieldKind::Text { default: None },
                    required: false,
                },
            ],
        }
    }

    #[test]
    fn memory_store_get_set_delete() {
        let store = MemorySecretStore::new();
        assert_eq!(store.get("deepl", "api_key").unwrap(), None);
        store.set("deepl", "api_key", "k1").unwrap();
        store.set("openai-compat", "api_key", "k2").unwrap();
        assert_eq!(
            store.get("deepl", "api_key").unwrap().as_deref(),
            Some("k1")
        );
        assert_eq!(
            store.get("openai-compat", "api_key").unwrap().as_deref(),
            Some("k2")
        );
        store.set("deepl", "api_key", "k3").unwrap();
        assert_eq!(
            store.get("deepl", "api_key").unwrap().as_deref(),
            Some("k3")
        );
        store.delete("deepl", "api_key").unwrap();
        store.delete("deepl", "api_key").unwrap();
        assert_eq!(store.get("deepl", "api_key").unwrap(), None);
        assert_eq!(store.len(), 1);
    }

    #[test]
    fn debug_never_shows_values() {
        let store = MemorySecretStore::new();
        store.set("deepl", "api_key", "sk-super-secreto").unwrap();
        assert!(!format!("{store:?}").contains("sk-super-secreto"));
        assert!(!format!("{:?}", CredentialManager::new()).contains("sk-"));
    }

    #[test]
    fn save_splits_secrets_from_the_config() {
        let schema = schema();
        let store = MemorySecretStore::new();
        let mut config = AppConfig::default();
        let mut values = SettingsValues::with_defaults(&schema, []);
        values.set("api_key", SettingValue::Text("sk-12345".into()));
        values.set("temperature", SettingValue::Number(0.9));

        save_settings(&schema, "openai-compat", &values, &mut config, &store).unwrap();

        assert_eq!(
            store.get("openai-compat", "api_key").unwrap().as_deref(),
            Some("sk-12345")
        );
        let section = &config.provider_settings["openai-compat"];
        assert!(!section.contains_key("api_key"));
        assert_eq!(section["temperature"], ConfigValue::Number(0.9));
        // El secreto no aparece en ninguna parte del TOML.
        let toml = toml::to_string_pretty(&config).unwrap();
        assert!(!toml.contains("sk-12345"), "{toml}");
    }

    #[test]
    fn load_joins_defaults_config_and_secrets() {
        let schema = schema();
        let store = MemorySecretStore::new();
        let mut config = AppConfig::default();
        let mut values = SettingsValues::with_defaults(&schema, []);
        values.set("api_key", SettingValue::Text("sk-1".into()));
        values.set("base_url", SettingValue::Text("http://local/v1".into()));
        values.set("stream", SettingValue::Toggle(false));
        save_settings(&schema, "p", &values, &mut config, &store).unwrap();

        let loaded = load_settings(&schema, "p", &config, &store).unwrap();
        assert_eq!(loaded, values);
        assert_eq!(loaded.number("temperature"), Some(0.3));
        assert!(loaded.missing(&schema).is_empty());

        // Un proveedor sin nada guardado solo trae los defectos y le faltan los obligatorios.
        let empty = load_settings(&schema, "otro", &config, &store).unwrap();
        assert_eq!(empty.text("base_url"), Some("https://api.example.com"));
        assert_eq!(empty.missing(&schema), ["api_key"]);
    }

    #[test]
    fn blank_or_missing_secret_keeps_the_stored_one() {
        let schema = schema();
        let store = MemorySecretStore::new();
        let mut config = AppConfig::default();
        store.set("p", "api_key", "viejo").unwrap();

        // Ausente (un formulario que no muestra la key).
        let values = SettingsValues::with_defaults(&schema, []);
        save_settings(&schema, "p", &values, &mut config, &store).unwrap();
        assert_eq!(store.get("p", "api_key").unwrap().as_deref(), Some("viejo"));

        // En blanco.
        let mut values = SettingsValues::with_defaults(&schema, []);
        values.set("api_key", SettingValue::Text("   ".into()));
        save_settings(&schema, "p", &values, &mut config, &store).unwrap();
        assert_eq!(store.get("p", "api_key").unwrap().as_deref(), Some("viejo"));

        // Uno nuevo reemplaza al anterior.
        values.set("api_key", SettingValue::Text(" nuevo ".into()));
        save_settings(&schema, "p", &values, &mut config, &store).unwrap();
        assert_eq!(store.get("p", "api_key").unwrap().as_deref(), Some("nuevo"));
    }

    #[test]
    fn clear_secret_deletes_only_that_credential() {
        let store = MemorySecretStore::new();
        store.set("p", "api_key", "uno").unwrap();
        store.set("otro", "api_key", "dos").unwrap();
        clear_secret(&store, "p", "api_key").unwrap();
        clear_secret(&store, "p", "api_key").unwrap();
        assert_eq!(store.get("p", "api_key").unwrap(), None);
        assert_eq!(
            store.get("otro", "api_key").unwrap().as_deref(),
            Some("dos")
        );
    }

    #[test]
    fn defaults_and_blank_texts_are_not_written_to_the_config() {
        let schema = schema();
        let store = MemorySecretStore::new();
        let mut config = AppConfig::default();
        let mut values = SettingsValues::with_defaults(&schema, []);
        // Todo igual al defecto, más un texto en blanco: no hay nada que guardar.
        values.set(
            "base_url",
            SettingValue::Text("https://api.example.com".into()),
        );
        values.set("variant", SettingValue::Text("American".into()));
        values.set("system_prompt", SettingValue::Text("   ".into()));
        save_settings(&schema, "p", &values, &mut config, &store).unwrap();
        assert!(config.provider_settings.is_empty());

        // Solo lo que difiere del defecto llega al archivo.
        values.set("variant", SettingValue::Text("British".into()));
        values.set("stream", SettingValue::Toggle(false));
        save_settings(&schema, "p", &values, &mut config, &store).unwrap();
        let section = &config.provider_settings["p"];
        assert_eq!(
            section.keys().map(String::as_str).collect::<Vec<_>>(),
            ["stream", "variant"]
        );

        // Volver al defecto quita la clave.
        values.set("variant", SettingValue::Text("American".into()));
        values.set("stream", SettingValue::Toggle(true));
        save_settings(&schema, "p", &values, &mut config, &store).unwrap();
        assert!(config.provider_settings.is_empty());
    }

    #[test]
    fn a_secret_in_the_toml_is_ignored() {
        let schema = schema();
        let store = MemorySecretStore::new();
        let mut config = AppConfig::default();
        config.provider_settings.insert(
            "p".into(),
            BTreeMap::from([("api_key".into(), ConfigValue::Text("filtrada".into()))]),
        );
        let loaded = load_settings(&schema, "p", &config, &store).unwrap();
        assert_eq!(loaded.text("api_key"), None);
    }

    #[test]
    fn wrong_typed_config_values_fall_back_to_defaults() {
        let schema = schema();
        let store = MemorySecretStore::new();
        let mut config = AppConfig::default();
        config.provider_settings.insert(
            "p".into(),
            BTreeMap::from([("temperature".into(), ConfigValue::Text("alta".into()))]),
        );
        let loaded = load_settings(&schema, "p", &config, &store).unwrap();
        assert_eq!(loaded.number("temperature"), Some(0.3));
    }

    #[test]
    fn select_outside_its_options_and_numbers_out_of_range_fall_back_with_a_warning() {
        let schema = schema();
        let store = MemorySecretStore::new();
        let mut config = AppConfig::default();
        config.provider_settings.insert(
            "p".into(),
            BTreeMap::from([
                ("variant".into(), ConfigValue::Text("sk-SECRETO".into())),
                ("temperature".into(), ConfigValue::Number(9.0)),
                ("stream".into(), ConfigValue::Toggle(false)),
            ]),
        );
        let (loaded, warnings) =
            load_settings_with_warnings(&schema, "p", &config, &store).unwrap();
        assert_eq!(loaded.text("variant"), Some("American"));
        assert_eq!(loaded.number("temperature"), Some(0.3));
        // Lo válido se conserva.
        assert_eq!(loaded.toggle("stream"), Some(false));
        let mut keys: Vec<&str> = warnings.iter().map(|w| w.key.as_str()).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "provider_settings.p.temperature",
                "provider_settings.p.variant"
            ]
        );
        assert!(!format!("{warnings:?}").contains("SECRETO"));

        // Los bordes del rango y las opciones válidas pasan; NaN no.
        for (variant, temperature, ok) in [
            ("British", 0.0, true),
            ("American", 2.0, true),
            ("British", f64::NAN, false),
            ("british", 1.0, false),
        ] {
            config.provider_settings.insert(
                "p".into(),
                BTreeMap::from([
                    ("variant".into(), ConfigValue::Text(variant.into())),
                    ("temperature".into(), ConfigValue::Number(temperature)),
                ]),
            );
            let (_, warnings) = load_settings_with_warnings(&schema, "p", &config, &store).unwrap();
            assert_eq!(warnings.is_empty(), ok, "{variant} {temperature}");
        }
    }

    #[test]
    fn non_text_secret_is_rejected_without_touching_anything() {
        let schema = schema();
        let store = MemorySecretStore::new();
        let mut config = AppConfig::default();
        store.set("p", "api_key", "intacto").unwrap();
        let mut values = SettingsValues::with_defaults(&schema, []);
        values.set("api_key", SettingValue::Toggle(true));
        let error = save_settings(&schema, "p", &values, &mut config, &store).unwrap_err();
        assert!(matches!(error, StorageError::InvalidValue { .. }));
        assert_eq!(
            store.get("p", "api_key").unwrap().as_deref(),
            Some("intacto")
        );
        assert!(config.provider_settings.is_empty());
    }

    #[test]
    fn unknown_keys_are_not_written_to_the_config() {
        let schema = schema();
        let store = MemorySecretStore::new();
        let mut config = AppConfig::default();
        let mut values = SettingsValues::with_defaults(&schema, []);
        values.set("campo_de_otra_version", SettingValue::Text("sk-x".into()));
        save_settings(&schema, "p", &values, &mut config, &store).unwrap();
        // Con solo valores por defecto y una clave desconocida, no queda nada que guardar.
        assert!(config.provider_settings.is_empty());
    }

    /// Contra el Administrador de credenciales real. No corre en CI:
    /// `cargo test -p nawisimi-storage -- --ignored`. Usa un servicio propio y borra lo que escribe.
    #[test]
    #[ignore = "usa el Administrador de credenciales real de Windows"]
    fn credential_manager_round_trip() {
        let store =
            CredentialManager::with_service(format!("nawisimi-test-{}", std::process::id()));
        let (provider, key) = ("prueba-storage", "api_key");

        // Se limpia antes y después, incluso si una aserción falla a la mitad.
        struct Cleanup<'a>(&'a CredentialManager);
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                let _ = self.0.delete("prueba-storage", "api_key");
            }
        }
        let _cleanup = Cleanup(&store);

        store.delete(provider, key).unwrap();
        assert_eq!(store.get(provider, key).unwrap(), None);
        store.set(provider, key, "valor-de-prueba").unwrap();
        assert_eq!(
            store.get(provider, key).unwrap().as_deref(),
            Some("valor-de-prueba")
        );
        store.set(provider, key, "otro-valor").unwrap();
        assert_eq!(
            store.get(provider, key).unwrap().as_deref(),
            Some("otro-valor")
        );
        store.delete(provider, key).unwrap();
        assert_eq!(store.get(provider, key).unwrap(), None);
        store.delete(provider, key).unwrap();
    }
}
