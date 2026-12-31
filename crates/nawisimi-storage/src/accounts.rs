//! Cuentas de un servicio (decisión 0016): varias configuraciones guardadas y una en uso.
//!
//! El id de una cuenta es su id de almacenamiento: sus valores van en `[provider_settings.<id>]` y
//! sus secretos en el `SecretStore` con ese `provider_id`. La lista va en
//! `[provider_accounts.<servicio>]`.

use std::fmt;

use nawisimi_core::settings_schema::{FieldKind, SettingsSchema, SettingsValues};
use serde::Serialize;

use crate::StorageError;
use crate::config::{AppConfig, is_valid_provider_id};
use crate::secrets::{SecretStore, clear_secret, load_settings};

/// Una cuenta guardada de un servicio.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct ProviderAccount {
    /// Id de almacenamiento, en kebab-case. No se repite entre servicios.
    pub id: String,
    /// Nombre que ve el usuario.
    pub name: String,
    /// Plantilla con la que se creó la cuenta, si se usó una.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
}

/// A mano: el nombre es texto libre y alguien podría pegar ahí una clave.
impl fmt::Debug for ProviderAccount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderAccount")
            .field("id", &self.id)
            .field("name", &"<oculto>")
            .field("template", &self.template)
            .finish()
    }
}

/// Las cuentas de un servicio.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ProviderAccounts {
    /// Id de la cuenta en uso. Va antes que la lista: en TOML, un valor suelto escrito después de
    /// `[[...accounts]]` pasaría a ser parte de la última cuenta.
    pub active: String,
    pub accounts: Vec<ProviderAccount>,
}

impl AppConfig {
    /// Cuentas del servicio; vacío si no tiene.
    pub fn accounts(&self, service_id: &str) -> &[ProviderAccount] {
        self.provider_accounts
            .get(service_id)
            .map_or(&[], |service| service.accounts.as_slice())
    }

    /// La cuenta en uso. `None` solo si el servicio no tiene cuentas.
    pub fn active_account(&self, service_id: &str) -> Option<&ProviderAccount> {
        let service = self.provider_accounts.get(service_id)?;
        service
            .accounts
            .iter()
            .find(|account| account.id == service.active)
            // Igual que al leer el archivo: un `active` que no existe vale por la primera.
            .or_else(|| service.accounts.first())
    }

    /// El `provider_id` con el que se cargan y guardan los valores del servicio: el de la cuenta en
    /// uso o, si no hay cuentas, el propio `service_id`.
    pub fn storage_id<'a>(&'a self, service_id: &'a str) -> &'a str {
        self.active_account(service_id)
            .map_or(service_id, |account| account.id.as_str())
    }
}

/// Un nombre en blanco dejaría una entrada invisible en los menús: se usa el id.
pub(crate) fn account_name(id: &str, name: &str) -> String {
    let name = name.trim();
    if name.is_empty() { id } else { name }.to_owned()
}

/// Id libre para una cuenta nueva: `{service_id}-{n}`, con `n` desde 2.
///
/// También mira `provider_settings`, para no heredar los valores de una sección que quedó sin
/// cuenta en la lista.
pub fn next_account_id(config: &AppConfig, service_id: &str) -> String {
    let highest = config
        .provider_accounts
        .values()
        .flat_map(|service| service.accounts.iter().map(|account| &account.id))
        .chain(config.provider_settings.keys())
        .filter_map(|id| account_number(service_id, id))
        .fold(1, u32::max);
    format!("{service_id}-{}", u64::from(highest) + 1)
}

/// Agrega una cuenta al final de la lista; si es la primera, queda en uso. Un nombre en blanco se
/// reemplaza por el id.
///
/// Falla si el id del servicio o el de la cuenta no son kebab-case, o si otra cuenta (de cualquier
/// servicio) ya usa el id: compartirían valores y claves.
pub fn add_account(
    config: &mut AppConfig,
    service_id: &str,
    mut account: ProviderAccount,
) -> Result<(), StorageError> {
    let invalid = |reason| StorageError::InvalidValue {
        key: format!("provider_accounts.{service_id}"),
        reason,
    };
    if !is_valid_provider_id(service_id) {
        return Err(invalid("el id del servicio no es kebab-case"));
    }
    if !is_valid_provider_id(&account.id) {
        return Err(invalid("el id de la cuenta no es kebab-case"));
    }
    let is_taken = config
        .provider_accounts
        .values()
        .flat_map(|service| &service.accounts)
        .any(|other| other.id == account.id);
    if is_taken {
        return Err(invalid("ya existe una cuenta con ese id"));
    }

    account.name = account_name(&account.id, &account.name);
    let service = config
        .provider_accounts
        .entry(service_id.to_owned())
        .or_default();
    if service.accounts.is_empty() {
        service.active.clone_from(&account.id);
    }
    service.accounts.push(account);
    Ok(())
}

/// Cambia el nombre de una cuenta (en blanco, pasa a ser el id). `false` si no existe.
pub fn rename_account(
    config: &mut AppConfig,
    service_id: &str,
    account_id: &str,
    name: &str,
) -> bool {
    let account = config
        .provider_accounts
        .get_mut(service_id)
        .and_then(|service| {
            service
                .accounts
                .iter_mut()
                .find(|account| account.id == account_id)
        });
    match account {
        Some(account) => {
            account.name = account_name(account_id, name);
            true
        }
        None => false,
    }
}

/// Pone una cuenta en uso. `false` si no existe.
pub fn activate_account(config: &mut AppConfig, service_id: &str, account_id: &str) -> bool {
    match config.provider_accounts.get_mut(service_id) {
        Some(service) if service.accounts.iter().any(|a| a.id == account_id) => {
            account_id.clone_into(&mut service.active);
            true
        }
        _ => false,
    }
}

/// Elimina una cuenta con sus valores y sus secretos. `Ok(false)` si no existe.
///
/// Si era la que estaba en uso, pasa a estarlo la primera de las que quedan; sin ninguna, se quita
/// la entrada del servicio.
pub fn remove_account(
    schema: &SettingsSchema,
    config: &mut AppConfig,
    service_id: &str,
    account_id: &str,
    store: &dyn SecretStore,
) -> Result<bool, StorageError> {
    if !config
        .accounts(service_id)
        .iter()
        .any(|a| a.id == account_id)
    {
        return Ok(false);
    }
    // Los secretos primero: si el almacén falla, la cuenta sigue en la lista y se puede reintentar,
    // en vez de dejar una clave guardada que ya nadie puede borrar desde la app.
    for field in schema.fields.iter().filter(|f| f.kind == FieldKind::Secret) {
        clear_secret(store, account_id, field.key)?;
    }
    config.provider_settings.remove(account_id);
    if let Some(service) = config.provider_accounts.get_mut(service_id) {
        service.accounts.retain(|account| account.id != account_id);
        match service.accounts.first() {
            Some(first) if service.active == account_id => service.active.clone_from(&first.id),
            Some(_) => {}
            None => {
                config.provider_accounts.remove(service_id);
            }
        }
    }
    Ok(true)
}

/// Agrega a la lista lo que está guardado para el servicio y no tiene cuenta. Devuelve si agregó
/// algo. Cubre dos casos:
///
/// - La configuración única de antes: pasa a ser la primera cuenta.
/// - Un `config.toml` que guardó una versión anterior: conserva las secciones
///   `[provider_settings.<servicio>-N]` pero no la lista. Sin esto, esas cuentas y sus claves
///   quedarían guardadas sin forma de verlas ni borrarlas.
///
/// Cada cuenta usa como id el de su sección, así que no se mueve ningún valor ni ninguna clave.
/// `describe` recibe los valores guardados y devuelve el nombre y la plantilla.
pub fn recover_accounts(
    schema: &SettingsSchema,
    config: &mut AppConfig,
    service_id: &str,
    store: &dyn SecretStore,
    describe: impl Fn(&SettingsValues) -> (String, Option<String>),
) -> Result<bool, StorageError> {
    let mut numbered: Vec<u32> = config
        .provider_settings
        .keys()
        .filter_map(|id| account_number(service_id, id))
        .collect();
    numbered.sort_unstable();
    let mut has_base = config.provider_settings.contains_key(service_id);
    // Una clave sin sección solo cuenta si no hay lista: con ella, sería de una cuenta eliminada.
    if config.accounts(service_id).is_empty() {
        for field in schema.fields.iter().filter(|f| f.kind == FieldKind::Secret) {
            has_base = has_base || store.get(service_id, field.key)?.is_some();
        }
    }
    let candidates = has_base
        .then(|| service_id.to_owned())
        .into_iter()
        .chain(numbered.iter().map(|n| format!("{service_id}-{n}")));

    // Se reúnen antes de agregarlas: si el almacén falla, la lista queda como estaba.
    let mut found = Vec::new();
    for id in candidates {
        let is_listed = config
            .provider_accounts
            .values()
            .flat_map(|service| &service.accounts)
            .any(|account| account.id == id);
        if !is_listed {
            let (name, template) = describe(&load_settings(schema, &id, config, store)?);
            found.push(ProviderAccount { id, name, template });
        }
    }
    let recovered = !found.is_empty();
    for account in found {
        add_account(config, service_id, account)?;
    }
    Ok(recovered)
}

/// `N` de un id `{service_id}-N`. Solo la forma en que se escriben (sin ceros delante ni signo).
fn account_number(service_id: &str, id: &str) -> Option<u32> {
    let digits = id.strip_prefix(service_id)?.strip_prefix('-')?;
    let number: u32 = digits.parse().ok()?;
    (number.to_string() == digits).then_some(number)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::collections::BTreeMap;
    use std::fs;

    use nawisimi_core::settings_schema::{SettingValue, SettingsField};

    use super::*;
    use crate::config::{ConfigValue, LoadedConfig, load_with_warnings, save};
    use crate::secrets::{MemorySecretStore, save_settings};

    const SERVICE: &str = "openai-compat";

    /// Falla al borrar, como un Administrador de credenciales bloqueado.
    struct FailingStore(MemorySecretStore);

    impl SecretStore for FailingStore {
        fn get(&self, provider_id: &str, key: &str) -> Result<Option<String>, StorageError> {
            self.0.get(provider_id, key)
        }

        fn set(&self, provider_id: &str, key: &str, value: &str) -> Result<(), StorageError> {
            self.0.set(provider_id, key, value)
        }

        fn delete(&self, _: &str, _: &str) -> Result<(), StorageError> {
            Err(StorageError::Keyring("falla de prueba".to_owned()))
        }
    }

    fn schema() -> SettingsSchema {
        SettingsSchema {
            fields: vec![
                SettingsField {
                    key: "base_url",
                    label: "Base URL",
                    kind: FieldKind::Url { default: None },
                    required: true,
                },
                SettingsField {
                    key: "api_key",
                    label: "API key",
                    kind: FieldKind::Secret,
                    required: false,
                },
            ],
        }
    }

    fn account(id: &str, name: &str) -> ProviderAccount {
        ProviderAccount {
            id: id.to_owned(),
            name: name.to_owned(),
            template: None,
        }
    }

    fn ids(config: &AppConfig) -> Vec<&str> {
        config
            .accounts(SERVICE)
            .iter()
            .map(|account| account.id.as_str())
            .collect()
    }

    /// Dos cuentas con su URL y su clave; la primera en uso.
    fn two_accounts(store: &dyn SecretStore) -> AppConfig {
        let mut config = AppConfig::default();
        for (id, url, key) in [
            (SERVICE, "http://uno/v1", "sk-uno"),
            ("openai-compat-2", "http://dos/v1", "sk-dos"),
        ] {
            add_account(&mut config, SERVICE, account(id, id)).unwrap();
            let mut values = SettingsValues::with_defaults(&schema(), []);
            values.set("base_url", SettingValue::Text(url.into()));
            values.set("api_key", SettingValue::Text(key.into()));
            save_settings(&schema(), id, &values, &mut config, store).unwrap();
        }
        config
    }

    fn load_text(text: &str) -> LoadedConfig {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, text).unwrap();
        load_with_warnings(&path).unwrap()
    }

    fn warned_keys(loaded: &LoadedConfig) -> Vec<&str> {
        loaded.warnings.iter().map(|w| w.key.as_str()).collect()
    }

    #[test]
    fn a_service_without_accounts_stores_under_its_own_id() {
        let config = AppConfig::default();
        assert!(config.accounts(SERVICE).is_empty());
        assert_eq!(config.active_account(SERVICE), None);
        assert_eq!(config.storage_id(SERVICE), SERVICE);
    }

    #[test]
    fn accounts_survive_a_round_trip_through_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut config = two_accounts(&MemorySecretStore::new());
        let mut third = account("otro-servicio-2", "Otro \"local\"");
        third.template = Some("groq".into());
        add_account(&mut config, "otro-servicio", third).unwrap();
        assert!(activate_account(&mut config, SERVICE, "openai-compat-2"));

        save(&config, &path).unwrap();
        let loaded = load_with_warnings(&path).unwrap();
        assert_eq!(loaded.config, config);
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);

        let text = fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("[provider_accounts.openai-compat]\nactive = \"openai-compat-2\""),
            "{text}"
        );
        assert!(
            text.contains("[[provider_accounts.openai-compat.accounts]]"),
            "{text}"
        );
        // Sin plantilla no se escribe la clave.
        assert_eq!(text.matches("template = ").count(), 1, "{text}");
    }

    #[test]
    fn an_old_file_without_accounts_loads_without_warnings() {
        let loaded = load_text("[provider_settings.openai-compat]\nmodel = \"x\"\n");
        assert!(loaded.config.provider_accounts.is_empty());
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        let text = toml::to_string_pretty(&loaded.config).unwrap();
        assert!(!text.contains("provider_accounts"), "{text}");
    }

    #[test]
    fn invalid_entries_are_dropped_with_a_warning_and_the_rest_loads() {
        let loaded = load_text(
            r#"
[provider_accounts.a-servicio]
active = "cuenta"
extra = 1
accounts = [
    { id = "cuenta", name = "  ", color = "rojo" },
    { id = "cuenta", name = "repetida" },
    { id = "Mal_Id", name = "x" },
    { name = "sin id" },
    { id = 5 },
    { id = "mal-nombre", name = 3 },
    { id = "mal-plantilla", template = true },
    "suelta",
    { id = "sin-nombre" },
]

[provider_accounts.b-servicio]
accounts = [{ id = "cuenta", name = "de otro servicio" }]

[provider_accounts.c-servicio]
active = "x"

[provider_accounts.d-servicio]
accounts = "ninguna"

[provider_accounts.Mal_Servicio]
accounts = [{ id = "perdida" }]
"#,
        );
        let config = &loaded.config;
        assert_eq!(
            config.accounts("a-servicio"),
            [
                account("cuenta", "cuenta"),
                account("mal-nombre", "mal-nombre"),
                account("mal-plantilla", "mal-plantilla"),
                account("sin-nombre", "sin-nombre")
            ]
        );
        assert_eq!(config.provider_accounts.len(), 1, "{config:?}");

        let keys = warned_keys(&loaded);
        for expected in [
            "provider_accounts.a-servicio.extra",
            "provider_accounts.a-servicio.accounts[0].color",
            "provider_accounts.a-servicio.accounts[1].id",
            "provider_accounts.a-servicio.accounts[2].id",
            "provider_accounts.a-servicio.accounts[3].id",
            "provider_accounts.a-servicio.accounts[4].id",
            "provider_accounts.a-servicio.accounts[5].name",
            "provider_accounts.a-servicio.accounts[6].template",
            "provider_accounts.a-servicio.accounts[7]",
            "provider_accounts.b-servicio.accounts[0].id",
            "provider_accounts.b-servicio",
            "provider_accounts.c-servicio",
            "provider_accounts.d-servicio.accounts",
            "provider_accounts.Mal_Servicio",
        ] {
            assert!(
                keys.contains(&expected),
                "falta el aviso de {expected}: {keys:?}"
            );
        }

        for text in ["provider_accounts = 3\n", "[provider_accounts]\nx = 3\n"] {
            let loaded = load_text(text);
            assert!(loaded.config.provider_accounts.is_empty());
            assert_eq!(loaded.warnings.len(), 1, "{text}");
        }
    }

    #[test]
    fn account_warnings_never_repeat_values() {
        let loaded = load_text(
            r#"
[provider_accounts.servicio]
active = "sk-secreto-1"
accounts = [
    { id = "buena", name = "sk-SECRETO-2", otra = "sk-SECRETO-3" },
    { id = "SK-SECRETO-4" },
    { id = "buena", name = "sk-SECRETO-5" },
    { id = "rara", name = ["sk-SECRETO-6"] },
    "sk-SECRETO-7",
]
"#,
        );
        assert_eq!(loaded.warnings.len(), 6, "{:?}", loaded.warnings);
        let shown = format!("{:?}", loaded.warnings).to_lowercase();
        assert!(!shown.contains("secreto"), "{shown}");
        // El nombre tampoco sale en el `Debug` de la configuración.
        assert!(!format!("{:?}", loaded.config).contains("SECRETO"));
    }

    #[test]
    fn a_missing_or_unknown_active_account_means_the_first_one() {
        let list = "accounts = [{ id = \"uno\" }, { id = \"dos\" }]\n";
        for (active, warned) in [("", false), ("active = \"tres\"\n", true)] {
            let loaded = load_text(&format!("[provider_accounts.servicio]\n{active}{list}"));
            assert_eq!(loaded.config.storage_id("servicio"), "uno");
            assert_eq!(loaded.config.provider_accounts["servicio"].active, "uno");
            let expected: &[&str] = if warned {
                &["provider_accounts.servicio.active"]
            } else {
                &[]
            };
            assert_eq!(warned_keys(&loaded), expected, "{active}");
        }
        let loaded = load_text(&format!("[provider_accounts.servicio]\nactive = 2\n{list}"));
        assert_eq!(loaded.config.storage_id("servicio"), "uno");
        assert_eq!(warned_keys(&loaded), ["provider_accounts.servicio.active"]);
    }

    #[test]
    fn add_rename_and_activate() {
        let mut config = AppConfig::default();
        add_account(&mut config, SERVICE, account("uno", " Uno ")).unwrap();
        add_account(&mut config, SERVICE, account("dos", "")).unwrap();
        assert_eq!(ids(&config), ["uno", "dos"]);
        assert_eq!(config.storage_id(SERVICE), "uno");
        assert_eq!(config.accounts(SERVICE)[0].name, "Uno");
        assert_eq!(config.accounts(SERVICE)[1].name, "dos");

        assert!(rename_account(&mut config, SERVICE, "dos", "Local"));
        assert_eq!(config.accounts(SERVICE)[1].name, "Local");
        assert!(rename_account(&mut config, SERVICE, "dos", "  "));
        assert_eq!(config.accounts(SERVICE)[1].name, "dos");
        assert!(activate_account(&mut config, SERVICE, "dos"));
        assert_eq!(config.storage_id(SERVICE), "dos");

        let before = config.clone();
        assert!(!rename_account(&mut config, SERVICE, "tres", "x"));
        assert!(!activate_account(&mut config, SERVICE, "tres"));
        assert!(!rename_account(&mut config, "otro", "uno", "x"));
        assert!(!activate_account(&mut config, "otro", "uno"));
        for (service, id) in [
            (SERVICE, "uno"),
            // Repetido en otro servicio.
            ("otro", "uno"),
            (SERVICE, "Mal_Id"),
            ("Mal_Servicio", "tres"),
        ] {
            let error = add_account(&mut config, service, account(id, "x")).unwrap_err();
            assert!(matches!(error, StorageError::InvalidValue { .. }), "{id}");
        }
        assert_eq!(config, before);
    }

    #[test]
    fn next_id_is_above_every_one_in_use() {
        let mut config = AppConfig::default();
        assert_eq!(next_account_id(&config, SERVICE), "openai-compat-2");
        add_account(&mut config, SERVICE, account(SERVICE, "x")).unwrap();
        add_account(&mut config, SERVICE, account("openai-compat-4", "x")).unwrap();
        assert_eq!(next_account_id(&config, SERVICE), "openai-compat-5");
        // Una sección sin cuenta en la lista también ocupa su número.
        for id in ["openai-compat-7", "openai-compat-x", "otro-30"] {
            config.provider_settings.insert(id.into(), BTreeMap::new());
        }
        assert_eq!(next_account_id(&config, SERVICE), "openai-compat-8");
    }

    #[test]
    fn each_account_keeps_its_own_key_and_none_reaches_the_toml() {
        let store = MemorySecretStore::new();
        let mut config = two_accounts(&store);
        for (id, url, key) in [
            (SERVICE, "http://uno/v1", "sk-uno"),
            ("openai-compat-2", "http://dos/v1", "sk-dos"),
        ] {
            assert!(activate_account(&mut config, SERVICE, id));
            let values =
                load_settings(&schema(), config.storage_id(SERVICE), &config, &store).unwrap();
            assert_eq!(values.text("base_url"), Some(url));
            assert_eq!(values.text("api_key"), Some(key));
        }
        let text = toml::to_string_pretty(&config).unwrap();
        assert!(!text.contains("sk-"), "{text}");
    }

    #[test]
    fn removing_the_active_account_activates_the_first_one_left() {
        let store = MemorySecretStore::new();
        let mut config = two_accounts(&store);
        add_account(&mut config, SERVICE, account("openai-compat-3", "x")).unwrap();
        assert!(activate_account(&mut config, SERVICE, "openai-compat-2"));

        let removed = remove_account(&schema(), &mut config, SERVICE, "openai-compat-2", &store);
        assert!(removed.unwrap());
        assert_eq!(ids(&config), [SERVICE, "openai-compat-3"]);
        assert_eq!(config.storage_id(SERVICE), SERVICE);
        assert!(!config.provider_settings.contains_key("openai-compat-2"));
        assert_eq!(store.get("openai-compat-2", "api_key").unwrap(), None);
        // La otra cuenta no se toca.
        assert!(config.provider_settings.contains_key(SERVICE));
        assert_eq!(
            store.get(SERVICE, "api_key").unwrap().as_deref(),
            Some("sk-uno")
        );
    }

    #[test]
    fn removing_another_account_keeps_the_active_one_and_the_last_removes_the_service() {
        let store = MemorySecretStore::new();
        let mut config = two_accounts(&store);
        assert!(activate_account(&mut config, SERVICE, "openai-compat-2"));

        assert!(remove_account(&schema(), &mut config, SERVICE, SERVICE, &store).unwrap());
        assert_eq!(config.storage_id(SERVICE), "openai-compat-2");
        assert_eq!(store.len(), 1);

        let before = config.clone();
        assert!(!remove_account(&schema(), &mut config, SERVICE, "no-existe", &store).unwrap());
        assert!(!remove_account(&schema(), &mut config, "otro", SERVICE, &store).unwrap());
        assert_eq!(config, before);

        let removed = remove_account(&schema(), &mut config, SERVICE, "openai-compat-2", &store);
        assert!(removed.unwrap());
        assert!(config.provider_accounts.is_empty());
        assert!(config.provider_settings.is_empty());
        assert!(store.is_empty());
        assert_eq!(config.storage_id(SERVICE), SERVICE);
    }

    #[test]
    fn a_failing_store_leaves_the_config_untouched() {
        let store = FailingStore(MemorySecretStore::new());
        let mut config = two_accounts(&store);
        let before = config.clone();
        let error = remove_account(&schema(), &mut config, SERVICE, SERVICE, &store).unwrap_err();
        assert!(matches!(error, StorageError::Keyring(_)));
        assert_eq!(config, before);
    }

    fn migrate(config: &mut AppConfig, store: &dyn SecretStore) -> bool {
        recover_accounts(&schema(), config, SERVICE, store, |values| {
            let name = values.text("base_url").unwrap_or("Sin URL").to_owned();
            (name, Some("custom".to_owned()))
        })
        .unwrap()
    }

    #[test]
    fn migration_turns_a_saved_section_into_the_first_account_once() {
        let store = MemorySecretStore::new();
        store.set(SERVICE, "api_key", "sk-vieja").unwrap();
        let mut config = AppConfig::default();
        config.provider_settings.insert(
            SERVICE.into(),
            BTreeMap::from([("base_url".into(), ConfigValue::Text("http://v/v1".into()))]),
        );
        let settings = config.provider_settings.clone();

        assert!(migrate(&mut config, &store));
        assert_eq!(
            config.accounts(SERVICE),
            [ProviderAccount {
                id: SERVICE.into(),
                name: "http://v/v1".into(),
                template: Some("custom".into()),
            }]
        );
        assert_eq!(config.storage_id(SERVICE), SERVICE);
        // No se mueve ni se cambia nada de lo guardado.
        assert_eq!(config.provider_settings, settings);
        assert_eq!(store.len(), 1);
        assert_eq!(
            store.get(SERVICE, "api_key").unwrap().as_deref(),
            Some("sk-vieja")
        );

        let migrated = config.clone();
        assert!(!migrate(&mut config, &store));
        assert_eq!(config, migrated);
    }

    #[test]
    fn migration_also_happens_with_only_a_secret_and_not_with_nothing() {
        let store = MemorySecretStore::new();
        let mut config = AppConfig::default();
        assert!(!migrate(&mut config, &store));
        assert_eq!(config, AppConfig::default());

        store.set(SERVICE, "api_key", "sk-vieja").unwrap();
        assert!(migrate(&mut config, &store));
        assert_eq!(ids(&config), [SERVICE]);
        assert_eq!(config.accounts(SERVICE)[0].name, "Sin URL");
    }

    #[test]
    fn sections_left_by_an_older_version_return_to_the_list() {
        let store = MemorySecretStore::new();
        let mut config = two_accounts(&store);
        for id in [
            "openai-compat-10",
            "openai-compat-x",
            "openai-compat-03",
            "deepl",
        ] {
            config.provider_settings.insert(id.into(), BTreeMap::new());
        }
        let settings = config.provider_settings.clone();
        // Una versión anterior guarda el archivo sin la lista, que no conoce.
        config.provider_accounts.clear();

        assert!(migrate(&mut config, &store));
        assert_eq!(
            ids(&config),
            [SERVICE, "openai-compat-2", "openai-compat-10"]
        );
        assert_eq!(config.storage_id(SERVICE), SERVICE);
        assert_eq!(config.provider_settings, settings);
        assert!(!migrate(&mut config, &store));
    }

    #[test]
    fn recovering_does_not_change_the_active_account_nor_revive_a_removed_one() {
        let store = MemorySecretStore::new();
        let mut config = two_accounts(&store);
        assert!(activate_account(&mut config, SERVICE, "openai-compat-2"));
        remove_account(&schema(), &mut config, SERVICE, SERVICE, &store).unwrap();
        assert!(!migrate(&mut config, &store));

        config
            .provider_settings
            .insert("openai-compat-5".into(), BTreeMap::new());
        assert!(migrate(&mut config, &store));
        assert_eq!(ids(&config), ["openai-compat-2", "openai-compat-5"]);
        assert_eq!(config.storage_id(SERVICE), "openai-compat-2");
    }
}
