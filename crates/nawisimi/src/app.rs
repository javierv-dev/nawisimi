//! Raíz de composición: carga la configuración, crea los proveedores y los conecta. Todo lo que la
//! interfaz necesita del resto de la app pasa por [`AppCore`].

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};

use anyhow::Context;
use nawisimi_core::ocr::OcrImage;
use nawisimi_core::settings_schema::{FieldKind, SettingValue, SettingsSchema, SettingsValues};
use nawisimi_core::tts::{AudioOutput, TtsProvider};
use nawisimi_core::{Lang, Orchestrator, ProviderError, TranslateProvider};
use nawisimi_ocr_paddle::Unavailable;
use nawisimi_platform_windows::audio::MediaPlayerOutput;
use nawisimi_providers::{openai_compat, openai_templates};
use nawisimi_storage::{
    AppConfig, CredentialManager, History, HistoryOutcome, HistoryResult, NewHistoryEntry,
    OcrEngine, ProviderAccount, SecretStore, StorageError, config,
};
use tokio::runtime::Handle;

use crate::ocr::{OcrService, Recognition};
use crate::registry;

static CORE: OnceLock<Arc<AppCore>> = OnceLock::new();

/// El núcleo de la app. Se crea una vez en `main` con [`init`].
pub fn core() -> &'static Arc<AppCore> {
    CORE.get()
        .expect("app::init se llama en main antes de crear las vistas")
}

pub fn init(runtime: Handle) -> anyhow::Result<&'static Arc<AppCore>> {
    let core = AppCore::load(runtime)?;
    Ok(CORE.get_or_init(|| core))
}

/// Un servicio activo que no se pudo crear (falta la API key, URL inválida…). La ventana lo
/// muestra como una tarjeta con el error y un acceso a la configuración.
#[derive(Debug, Clone)]
pub struct BrokenProvider {
    pub id: String,
    pub display_name: String,
    pub error: ProviderError,
}

pub struct AppCore {
    runtime: Handle,
    config_path: PathBuf,
    /// Única copia de la configuración (ver `AppConfig`): cada guardado escribe el archivo entero.
    config: Mutex<AppConfig>,
    secrets: Arc<dyn SecretStore>,
    /// `None` si no se pudo abrir: la app funciona igual, sin historial.
    history: Option<Arc<History>>,
    translators: RwLock<Translators>,
    tts: RwLock<Option<Arc<dyn TtsProvider>>>,
    audio: Arc<dyn AudioOutput>,
    /// Número de la última lectura pedida o detenida. Una síntesis que termina tarde solo suena si
    /// sigue siendo la última; así no pisa una lectura más nueva ni resucita una detenida.
    speech_generation: Arc<Mutex<u64>>,
    ocr: Arc<OcrService>,
}

struct Translators {
    orchestrator: Arc<Orchestrator>,
    broken: Vec<BrokenProvider>,
}

impl AppCore {
    fn load(runtime: Handle) -> anyhow::Result<Arc<Self>> {
        let config_path = config::default_path().context("no se encontró %APPDATA%")?;
        let mut loaded = config::load_with_warnings(&config_path).unwrap_or_else(|error| {
            // Un config.toml roto no impide abrir la app: se usa el de por defecto y el archivo
            // queda como está hasta que el usuario guarde la configuración.
            tracing::warn!("configuración ilegible ({error}); se usan los valores por defecto");
            config::LoadedConfig {
                config: AppConfig::default(),
                warnings: Vec::new(),
            }
        });
        for warning in &loaded.warnings {
            tracing::warn!("configuración: {warning}");
        }

        let history = nawisimi_storage::history::default_path()
            .and_then(History::open)
            .map(Arc::new)
            .map_err(|error| {
                tracing::error!(
                    "no se pudo abrir el historial ({error}); la app sigue sin historial"
                )
            })
            .ok();

        let secrets: Arc<dyn SecretStore> = Arc::new(CredentialManager::new());
        if let Err(error) = recover_accounts(&mut loaded.config, secrets.as_ref()) {
            tracing::warn!("no se pudieron leer las cuentas guardadas: {error}");
        }
        let translators = build_translators(&runtime, &loaded.config, secrets.as_ref());
        let tts = build_tts(&loaded.config, secrets.as_ref());

        Ok(Arc::new(Self {
            runtime,
            config_path,
            config: Mutex::new(loaded.config),
            secrets,
            history,
            translators: RwLock::new(translators),
            tts: RwLock::new(tts),
            audio: Arc::new(MediaPlayerOutput::new()),
            speech_generation: Arc::new(Mutex::new(0)),
            ocr: Arc::new(OcrService::new()),
        }))
    }

    pub fn runtime(&self) -> &Handle {
        &self.runtime
    }

    /// Copia de la configuración actual.
    pub fn config(&self) -> AppConfig {
        self.config
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Cambia la configuración, la guarda y, si cambió algo que afecta a los proveedores, vuelve a
    /// crearlos (eso lee el Administrador de credenciales y crea clientes HTTP, así que no se hace
    /// por un simple cambio de idioma o de tema). Las vistas que dependan de algo cambiado (atajos,
    /// tema, lista de servicios) se actualizan por su cuenta tras llamar a esto; ver
    /// `hotkeys::reload` y `views::main_window::refresh`.
    pub fn update_config(&self, change: impl FnOnce(&mut AppConfig)) -> anyhow::Result<()> {
        let rebuild_with = {
            let mut config = self.config.lock().unwrap_or_else(PoisonError::into_inner);
            let before = config.clone();
            change(&mut config);
            config::save(&config, &self.config_path)
                .context("no se pudo guardar la configuración")?;
            providers_changed(&before, &config).then(|| config.clone())
        };
        if let Some(snapshot) = rebuild_with {
            self.rebuild(&snapshot);
        }
        Ok(())
    }

    /// Valores de un proveedor (config.toml + Administrador de credenciales), para el formulario.
    pub fn provider_values(
        &self,
        schema: &SettingsSchema,
        provider_id: &str,
    ) -> anyhow::Result<SettingsValues> {
        let config = self.config();
        Ok(nawisimi_storage::load_settings(
            schema,
            provider_id,
            &config,
            self.secrets.as_ref(),
        )?)
    }

    /// Guarda los valores de un proveedor. Un secreto en blanco conserva el guardado.
    pub fn save_provider_values(
        &self,
        schema: &SettingsSchema,
        provider_id: &str,
        values: &SettingsValues,
    ) -> anyhow::Result<()> {
        let snapshot = {
            let mut config = self.config.lock().unwrap_or_else(PoisonError::into_inner);
            nawisimi_storage::save_settings(
                schema,
                provider_id,
                values,
                &mut config,
                self.secrets.as_ref(),
            )?;
            config::save(&config, &self.config_path)
                .context("no se pudo guardar la configuración")?;
            config.clone()
        };
        self.rebuild(&snapshot);
        Ok(())
    }

    /// Borra un secreto guardado (por ejemplo, la API key de un servicio).
    pub fn clear_secret(&self, provider_id: &str, key: &str) -> anyhow::Result<()> {
        nawisimi_storage::clear_secret(self.secrets.as_ref(), provider_id, key)?;
        let snapshot = self.config();
        self.rebuild(&snapshot);
        Ok(())
    }

    /// Guarda una cuenta con sus valores: la crea si su id no existe y, si no, la reemplaza. Con
    /// `activate` queda además en uso. Un secreto en blanco conserva el guardado.
    pub fn save_account(
        &self,
        schema: &SettingsSchema,
        service_id: &str,
        account: ProviderAccount,
        values: &SettingsValues,
        activate: bool,
    ) -> anyhow::Result<()> {
        let snapshot = {
            let mut config = self.config.lock().unwrap_or_else(PoisonError::into_inner);
            let updated = with_saved_account(
                schema,
                &config,
                service_id,
                account,
                values,
                activate,
                self.secrets.as_ref(),
                |updated| config::save(updated, &self.config_path),
            )?;
            *config = updated.clone();
            updated
        };
        self.rebuild(&snapshot);
        Ok(())
    }

    /// Pone en uso una cuenta guardada.
    pub fn activate_account(&self, service_id: &str, account_id: &str) -> anyhow::Result<()> {
        self.update_config(|config| {
            nawisimi_storage::activate_account(config, service_id, account_id);
        })
    }

    /// Elimina una cuenta con sus valores y su clave.
    pub fn remove_account(
        &self,
        schema: &SettingsSchema,
        service_id: &str,
        account_id: &str,
    ) -> anyhow::Result<()> {
        let (snapshot, written) = {
            let mut config = self.config.lock().unwrap_or_else(PoisonError::into_inner);
            nawisimi_storage::remove_account(
                schema,
                &mut config,
                service_id,
                account_id,
                self.secrets.as_ref(),
            )?;
            let written = config::save(&config, &self.config_path);
            (config.clone(), written)
        };
        // Aunque no se pueda escribir el archivo: la clave ya no existe y el servicio no debe
        // seguir usando la que tiene en memoria. El siguiente guardado completa la eliminación.
        self.rebuild(&snapshot);
        written.context("se borró la clave, pero no se pudo guardar la configuración")
    }

    /// Busca los modelos del servidor `base_url`. Con `typed_key` en blanco usa la clave guardada
    /// de la cuenta. `on_done` se llama desde un hilo de tokio.
    pub fn list_models(
        &self,
        base_url: String,
        typed_key: String,
        account_id: &str,
        on_done: impl FnOnce(Result<Vec<String>, ProviderError>) + Send + 'static,
    ) {
        let proxy = self.config().proxy;
        let key = if typed_key.trim().is_empty() {
            self.secrets
                .get(account_id, "api_key")
                .map_err(|error| ProviderError::Config(error.to_string()))
        } else {
            Ok(Some(typed_key))
        };
        self.runtime.spawn(async move {
            let result = match key {
                Ok(key) => {
                    openai_compat::list_models(&base_url, key.as_deref(), proxy.as_deref()).await
                }
                Err(error) => Err(error),
            };
            on_done(result);
        });
    }

    fn rebuild(&self, config: &AppConfig) {
        let translators = build_translators(&self.runtime, config, self.secrets.as_ref());
        *self
            .translators
            .write()
            .unwrap_or_else(PoisonError::into_inner) = translators;
        *self.tts.write().unwrap_or_else(PoisonError::into_inner) =
            build_tts(config, self.secrets.as_ref());
    }

    /// Orquestador con los servicios activos que se pudieron crear, en el orden configurado.
    pub fn orchestrator(&self) -> Arc<Orchestrator> {
        self.translators
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .orchestrator
            .clone()
    }

    /// Servicios activos que no se pudieron crear.
    pub fn broken_providers(&self) -> Vec<BrokenProvider> {
        self.translators
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .broken
            .clone()
    }

    /// Reconoce el texto de una captura con el motor de OCR elegido en la configuración. Si es
    /// PaddleOCR y falla, lo repite con el OCR de Windows (ver `crate::ocr`).
    pub async fn recognize_text(&self, image: &OcrImage) -> Recognition {
        let engine = self
            .config
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .ocr_engine;
        self.ocr.recognize(engine, image).await
    }

    /// Por qué PaddleOCR no puede funcionar en este equipo, o `None` si puede (Configuración lo
    /// avisa al elegirlo).
    pub fn paddle_unavailable(&self) -> Option<Unavailable> {
        self.ocr.paddle_unavailable()
    }

    /// Avisa que se guardó otro motor de OCR: al volver al de Windows, PaddleOCR libera su memoria.
    pub fn ocr_engine_changed(&self, engine: OcrEngine) {
        self.ocr.engine_changed(engine);
    }

    /// Cierra lo que la app tiene abierto fuera de su proceso: el motor de PaddleOCR. Se llama al
    /// salir, antes de que el actualizador de Velopack reemplace la carpeta de la app.
    pub fn shutdown(&self) {
        self.ocr.shutdown();
    }

    pub fn audio(&self) -> Arc<dyn AudioOutput> {
        self.audio.clone()
    }

    /// Detiene la lectura en curso y descarta las que todavía se estén sintetizando.
    pub fn stop_speaking(&self) {
        let mut generation = self
            .speech_generation
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *generation += 1;
        self.audio.stop();
    }

    /// Lee `text` en voz alta con la voz configurada; si falla, con la de Windows. `on_done`
    /// recibe `Err` con un mensaje para mostrar. Corta lo que estuviera sonando. Si antes de
    /// terminar de sintetizar se pide otra lectura o se llama a [`Self::stop_speaking`], esta no
    /// suena ni llama a `on_done`.
    pub fn speak(
        &self,
        text: String,
        lang: Option<Lang>,
        on_done: impl FnOnce(Result<(), String>) + Send + 'static,
    ) {
        let generation = {
            let mut generation = self
                .speech_generation
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            *generation += 1;
            self.audio.stop();
            *generation
        };
        let primary = self
            .tts
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let audio = self.audio.clone();
        let latest = self.speech_generation.clone();
        self.runtime.spawn(async move {
            let is_current =
                || *latest.lock().unwrap_or_else(PoisonError::into_inner) == generation;
            let lang = lang.or_else(|| nawisimi_core::detect::detect(&text));
            let mut result = Err(ProviderError::Config("no hay voz configurada".into()));
            if let Some(provider) = &primary {
                result = provider.synthesize(&text, lang).await;
            }
            if let Err(error) = &result
                && is_current()
            {
                tracing::warn!(
                    kind = error_kind(error),
                    "falló la voz configurada; se prueba con la voz de Windows"
                );
                let fallback = (registry::WINDOWS_SPEECH.build)(&SettingsValues::default());
                if let Ok(fallback) = fallback {
                    result = fallback.synthesize(&text, lang).await;
                }
            }
            // Se reproduce con el candado tomado: si otra lectura llega justo ahora, espera.
            let outcome = {
                let current = latest.lock().unwrap_or_else(PoisonError::into_inner);
                (*current == generation).then(|| result.and_then(|speech| audio.play(&speech)))
            };
            if let Some(outcome) = outcome {
                if let Err(error) = &outcome {
                    tracing::warn!(kind = error_kind(error), "no se pudo leer en voz alta");
                }
                on_done(outcome.map_err(|error| crate::i18n::error_text(&error)));
            }
        });
    }

    /// Guarda una traducción en el historial, sin bloquear. `results` va en el orden de las
    /// tarjetas: `Ok(texto)` o `Err(mensaje)`. El mensaje de un error se guarda tal como se mostró,
    /// en el idioma de la interfaz de ese momento: no se vuelve a traducir si el idioma cambia.
    pub fn record_history(
        &self,
        source_text: String,
        source_lang: Option<Lang>,
        target_lang: Lang,
        results: Vec<(String, Result<String, String>)>,
    ) {
        let Some(history) = self.history.clone() else {
            return;
        };
        let entry = NewHistoryEntry {
            source_text,
            source_lang,
            target_lang,
            results: results
                .into_iter()
                .map(|(provider_id, result)| HistoryResult {
                    provider_id,
                    outcome: match result {
                        Ok(text) => HistoryOutcome::Translation(text),
                        // En el idioma en que se mostró; ver la nota de arriba.
                        Err(message) => HistoryOutcome::Failed(message),
                    },
                })
                .collect(),
            is_favorite: false,
        };
        self.runtime.spawn_blocking(move || {
            if let Err(error) = history.add(&entry) {
                tracing::error!("no se pudo guardar en el historial: {error}");
            }
        });
    }

    pub fn history(&self) -> Option<Arc<History>> {
        self.history.clone()
    }
}

/// Categoría del error para los logs: sin el mensaje, que podría traer la URL (con el texto del
/// usuario), valores de configuración o datos del servicio.
pub fn error_kind(error: &ProviderError) -> &'static str {
    match error {
        ProviderError::Config(_) => "configuración",
        ProviderError::Network(_) => "red",
        ProviderError::Auth => "autenticación",
        ProviderError::RateLimited => "límite de uso",
        ProviderError::Api { .. } => "respuesta de error",
        ProviderError::InvalidResponse(_) => "respuesta inválida",
        ProviderError::UnsupportedLang(_) => "idioma no admitido",
        ProviderError::NotInstalled { .. } => "componente faltante",
        ProviderError::ImageTooLarge { .. } => "imagen grande",
        ProviderError::System(_) => "sistema",
    }
}

/// Código HTTP del error para los logs, si lo tiene: solo el número, nunca el mensaje.
pub fn error_status(error: &ProviderError) -> Option<u16> {
    match error {
        ProviderError::Api { status, .. } => Some(*status),
        _ => None,
    }
}

/// Id para una cuenta nueva. La primera usa el del servicio, que es el único que lee una versión
/// anterior de la app.
pub fn new_account_id(config: &AppConfig, service_id: &str) -> String {
    let is_free = config.accounts(service_id).is_empty()
        && !config.provider_settings.contains_key(service_id);
    if is_free {
        service_id.to_owned()
    } else {
        nawisimi_storage::next_account_id(config, service_id)
    }
}

/// Copia de `config` con la cuenta guardada, después de escribirla con `write`. Trabaja sobre una
/// copia para que un fallo no deje en memoria una cuenta que no está en el disco.
#[allow(clippy::too_many_arguments)]
fn with_saved_account(
    schema: &SettingsSchema,
    config: &AppConfig,
    service_id: &str,
    account: ProviderAccount,
    values: &SettingsValues,
    activate: bool,
    secrets: &dyn SecretStore,
    write: impl FnOnce(&AppConfig) -> Result<(), StorageError>,
) -> anyhow::Result<AppConfig> {
    let mut updated = config.clone();
    let id = account.id.clone();
    let is_new = !config.accounts(service_id).iter().any(|a| a.id == id);
    // Para devolver las claves a como estaban si no se puede escribir el archivo: una clave nueva
    // con la URL anterior se enviaría a otro servidor.
    let mut previous = Vec::new();
    for field in schema.fields.iter().filter(|f| f.kind == FieldKind::Secret) {
        previous.push((field.key, secrets.get(&id, field.key)?));
    }
    if is_new {
        // Por si no se pudo al arrancar: la cuenta nueva no debe ocultar lo que ya había.
        recover_accounts(&mut updated, secrets)?;
        nawisimi_storage::add_account(&mut updated, service_id, account)?;
    } else {
        nawisimi_storage::rename_account(&mut updated, service_id, &id, &account.name);
    }
    if activate {
        nawisimi_storage::activate_account(&mut updated, service_id, &id);
    }
    let saved = save_values(schema, &id, values, &mut updated, is_new, secrets)
        .and_then(|()| write(&updated));
    if let Err(error) = saved {
        for (key, value) in previous {
            let restored = match value {
                Some(value) => secrets.set(&id, key, &value),
                None => secrets.delete(&id, key),
            };
            if let Err(error) = restored {
                tracing::warn!("no se pudo restaurar la clave de la cuenta: {error}");
            }
        }
        return Err(error).context("no se pudo guardar la configuración");
    }
    Ok(updated)
}

/// Como `save_settings`, pero una cuenta nueva no hereda una clave que quedó guardada con su id (de
/// un `config.toml` que se borró): se enviaría a un servidor que no es el suyo.
fn save_values(
    schema: &SettingsSchema,
    id: &str,
    values: &SettingsValues,
    config: &mut AppConfig,
    is_new: bool,
    secrets: &dyn SecretStore,
) -> Result<(), StorageError> {
    if is_new {
        for field in schema.fields.iter().filter(|f| f.kind == FieldKind::Secret) {
            secrets.delete(id, field.key)?;
        }
    }
    nawisimi_storage::save_settings(schema, id, values, config, secrets)
}

/// Convierte la configuración única de versiones anteriores en la primera cuenta (decisión 0016).
/// Queda en memoria hasta el siguiente guardado; repetirlo en cada arranque da lo mismo.
fn recover_accounts(
    config: &mut AppConfig,
    secrets: &dyn SecretStore,
) -> Result<bool, StorageError> {
    let descriptor = registry::ACCOUNTS_SERVICE;
    nawisimi_storage::recover_accounts(
        &(descriptor.settings_schema)(),
        config,
        descriptor.id,
        secrets,
        |values| match openai_templates::template_for_url(
            values.text("base_url").unwrap_or_default(),
        ) {
            Some(template) => (template.name.to_owned(), Some(template.id.to_owned())),
            None => (descriptor.display_name.to_owned(), None),
        },
    )
}

/// Crea los servicios activos. El proxy global llega a cada uno como `proxy_url`.
fn build_translators(
    runtime: &Handle,
    config: &AppConfig,
    secrets: &dyn SecretStore,
) -> Translators {
    let mut providers: Vec<Arc<dyn TranslateProvider>> = Vec::new();
    let mut broken = Vec::new();
    for id in &config.enabled_providers {
        let Some(descriptor) = registry::find_translate(id) else {
            tracing::warn!(provider = %id, "el proveedor no está en este binario; se ignora");
            continue;
        };
        // Un servicio con cuentas se crea con los valores de la que está en uso.
        let storage_id = config.storage_id(id);
        let built = load_values(&descriptor.settings_schema, storage_id, config, secrets)
            .and_then(|values| (descriptor.build)(&values));
        match built {
            Ok(provider) => providers.push(provider),
            Err(error) => {
                tracing::warn!(provider = %id, kind = error_kind(&error), "no se pudo crear el proveedor");
                broken.push(BrokenProvider {
                    id: id.clone(),
                    display_name: config
                        .active_account(id)
                        .map_or(descriptor.display_name, |account| account.name.as_str())
                        .to_owned(),
                    error,
                });
            }
        }
    }
    Translators {
        orchestrator: Arc::new(Orchestrator::new(runtime.clone(), providers)),
        broken,
    }
}

/// ¿Cambió algo que obliga a volver a crear los proveedores? El resto (idioma, atajos, tema)
/// no los toca.
fn providers_changed(before: &AppConfig, after: &AppConfig) -> bool {
    before.enabled_providers != after.enabled_providers
        || before.proxy != after.proxy
        || before.provider_settings != after.provider_settings
        || before.provider_accounts != after.provider_accounts
        || before.tts_provider != after.tts_provider
}

fn build_tts(config: &AppConfig, secrets: &dyn SecretStore) -> Option<Arc<dyn TtsProvider>> {
    let descriptor = registry::find_tts(&config.tts_provider).unwrap_or(registry::WINDOWS_SPEECH);
    load_values(&descriptor.settings_schema, descriptor.id, config, secrets)
        .and_then(|values| (descriptor.build)(&values))
        .map_err(|error| {
            tracing::warn!(
                provider = descriptor.id,
                kind = error_kind(&error),
                "no se pudo crear la voz"
            );
        })
        .ok()
}

fn load_values(
    schema: &fn() -> SettingsSchema,
    id: &str,
    config: &AppConfig,
    secrets: &dyn SecretStore,
) -> Result<SettingsValues, ProviderError> {
    let mut values = nawisimi_storage::load_settings(&schema(), id, config, secrets)
        .map_err(|error| ProviderError::Config(error.to_string()))?;
    if let Some(proxy) = &config.proxy {
        values.set("proxy_url", SettingValue::Text(proxy.clone()));
    }
    Ok(values)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use nawisimi_storage::MemorySecretStore;

    use super::*;

    #[test]
    fn only_provider_related_changes_rebuild() {
        let base = AppConfig::default();
        let mut other = base.clone();
        other.target_lang = Lang::French;
        other.theme = nawisimi_storage::ThemeMode::Dark;
        assert!(!providers_changed(&base, &other));

        let mut other = base.clone();
        other.enabled_providers.push("deepl".into());
        assert!(providers_changed(&base, &other));

        let mut other = base.clone();
        other.proxy = Some("http://127.0.0.1:7890".into());
        assert!(providers_changed(&base, &other));

        let mut other = base.clone();
        other.tts_provider = "windows-speech".into();
        assert!(providers_changed(&base, &other));
    }

    const SERVICE: &str = registry::ACCOUNTS_SERVICE.id;

    fn schema() -> SettingsSchema {
        (registry::ACCOUNTS_SERVICE.settings_schema)()
    }

    fn account(id: &str, name: &str) -> ProviderAccount {
        ProviderAccount {
            id: id.into(),
            name: name.into(),
            template: None,
        }
    }

    fn values(model: &str, key: &str) -> SettingsValues {
        let mut values = SettingsValues::default();
        values.set("model", SettingValue::Text(model.into()));
        values.set("api_key", SettingValue::Text(key.into()));
        values
    }

    /// Guarda sin tocar el disco.
    fn save(
        config: &AppConfig,
        account: ProviderAccount,
        values: &SettingsValues,
        activate: bool,
        store: &MemorySecretStore,
    ) -> AppConfig {
        with_saved_account(
            &schema(),
            config,
            SERVICE,
            account,
            values,
            activate,
            store,
            |_| Ok(()),
        )
        .unwrap()
    }

    #[test]
    fn switching_accounts_rebuilds_the_service_with_the_other_model() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let store = MemorySecretStore::new();
        let mut config = AppConfig {
            enabled_providers: vec![SERVICE.into()],
            ..AppConfig::default()
        };
        config = save(
            &config,
            account(SERVICE, "Uno"),
            &values("m1", "k1"),
            false,
            &store,
        );
        let second = new_account_id(&config, SERVICE);
        config = save(
            &config,
            account(&second, "Dos"),
            &values("m2", "k2"),
            false,
            &store,
        );

        let model = |config: &AppConfig| {
            build_translators(runtime.handle(), config, &store)
                .orchestrator
                .providers()[0]
                .display_name()
                .to_owned()
        };
        assert_eq!(model(&config), "m1");
        let before = config.clone();
        assert!(nawisimi_storage::activate_account(
            &mut config,
            SERVICE,
            &second
        ));
        assert!(providers_changed(&before, &config));
        assert_eq!(model(&config), "m2");
        // Cada cuenta conserva su clave.
        assert_eq!(
            store.get(SERVICE, "api_key").unwrap().as_deref(),
            Some("k1")
        );
        assert_eq!(
            store.get(&second, "api_key").unwrap().as_deref(),
            Some("k2")
        );
    }

    #[test]
    fn a_failed_save_of_a_new_account_leaves_no_key_behind() {
        let store = MemorySecretStore::new();
        let result = with_saved_account(
            &schema(),
            &AppConfig::default(),
            SERVICE,
            account(SERVICE, "Uno"),
            &values("m1", "k1"),
            true,
            &store,
            |_| {
                Err(StorageError::InvalidValue {
                    key: "x".into(),
                    reason: "prueba",
                })
            },
        );
        assert!(result.is_err());
        assert!(store.is_empty());
    }

    #[test]
    fn a_failed_save_of_an_existing_account_restores_its_key() {
        let store = MemorySecretStore::new();
        let config = save(
            &AppConfig::default(),
            account(SERVICE, "Uno"),
            &values("m1", "k1"),
            true,
            &store,
        );
        let result = with_saved_account(
            &schema(),
            &config,
            SERVICE,
            account(SERVICE, "Uno"),
            &values("m1", "k2"),
            true,
            &store,
            |_| {
                Err(StorageError::InvalidValue {
                    key: "x".into(),
                    reason: "prueba",
                })
            },
        );
        assert!(result.is_err());
        assert_eq!(
            store.get(SERVICE, "api_key").unwrap().as_deref(),
            Some("k1")
        );
    }

    #[test]
    fn the_first_account_replaces_a_key_left_under_the_service_id() {
        let store = MemorySecretStore::new();
        store.set(SERVICE, "api_key", "olvidada").unwrap();
        let id = new_account_id(&AppConfig::default(), SERVICE);
        assert_eq!(id, SERVICE);
        let config = save(
            &AppConfig::default(),
            account(&id, "Local"),
            &values("m", ""),
            true,
            &store,
        );
        assert_eq!(config.accounts(SERVICE).len(), 1);
        assert!(store.is_empty());
    }

    #[test]
    fn a_new_account_never_inherits_a_forgotten_key() {
        let store = MemorySecretStore::new();
        let id = "openai-compat-2";
        store.set(id, "api_key", "olvidada").unwrap();
        let config = save(
            &AppConfig::default(),
            account(id, "Local"),
            &values("m", ""),
            true,
            &store,
        );
        assert_eq!(config.storage_id(SERVICE), id);
        assert_eq!(store.get(id, "api_key").unwrap(), None);
    }

    #[test]
    fn the_previous_configuration_becomes_an_account_named_after_its_server() {
        let store = MemorySecretStore::new();
        let mut config = AppConfig::default();
        let mut old = values("m", "k");
        old.set(
            "base_url",
            SettingValue::Text("https://openrouter.ai/api/v1/".into()),
        );
        nawisimi_storage::save_settings(&schema(), SERVICE, &old, &mut config, &store).unwrap();
        let settings = config.provider_settings.clone();

        assert!(recover_accounts(&mut config, &store).unwrap());
        let active = config.active_account(SERVICE).unwrap();
        assert_eq!(
            (active.id.as_str(), active.name.as_str()),
            (SERVICE, "OpenRouter")
        );
        assert_eq!(active.template.as_deref(), Some("openrouter"));
        assert_eq!(config.provider_settings, settings);
        assert_ne!(new_account_id(&config, SERVICE), SERVICE);
    }
}
