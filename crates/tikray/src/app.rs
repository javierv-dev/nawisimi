//! Raíz de composición: carga la configuración, crea los proveedores y los conecta. Todo lo que la
//! interfaz necesita del resto de la app pasa por [`AppCore`].

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};

use anyhow::Context;
use tikray_core::ocr::OcrProvider;
use tikray_core::settings_schema::{SettingValue, SettingsValues};
use tikray_core::tts::{AudioOutput, TtsProvider};
use tikray_core::{Lang, Orchestrator, ProviderError, TranslateProvider};
use tikray_platform_windows::audio::MediaPlayerOutput;
use tikray_platform_windows::ocr::WindowsOcr;
use tikray_storage::{
    AppConfig, CredentialManager, History, HistoryOutcome, HistoryResult, NewHistoryEntry,
    SecretStore, config,
};
use tokio::runtime::Handle;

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
    ocr: Arc<dyn OcrProvider>,
}

struct Translators {
    orchestrator: Arc<Orchestrator>,
    broken: Vec<BrokenProvider>,
}

impl AppCore {
    fn load(runtime: Handle) -> anyhow::Result<Arc<Self>> {
        let config_path = config::default_path().context("no se encontró %APPDATA%")?;
        let loaded = config::load_with_warnings(&config_path).unwrap_or_else(|error| {
            // Un config.toml roto no impide abrir la app: se usa el de por defecto y el archivo
            // queda como está hasta que el usuario guarde la configuración.
            eprintln!("[config] {error}; se usan los valores por defecto");
            config::LoadedConfig {
                config: AppConfig::default(),
                warnings: Vec::new(),
            }
        });
        for warning in &loaded.warnings {
            eprintln!("[config] {warning}");
        }

        let history = tikray_storage::history::default_path()
            .and_then(History::open)
            .map(Arc::new)
            .map_err(|error| eprintln!("[historial] {error}; la app sigue sin historial"))
            .ok();

        let secrets: Arc<dyn SecretStore> = Arc::new(CredentialManager::new());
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
            ocr: Arc::new(WindowsOcr::new()),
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

    /// Cambia la configuración, la guarda y vuelve a crear los proveedores. Las vistas que
    /// dependan de algo cambiado (atajos, tema, lista de servicios) se actualizan por su cuenta
    /// tras llamar a esto; ver `hotkeys::reload` y `views::main_window::refresh`.
    pub fn update_config(&self, change: impl FnOnce(&mut AppConfig)) -> anyhow::Result<()> {
        let snapshot = {
            let mut config = self.config.lock().unwrap_or_else(PoisonError::into_inner);
            change(&mut config);
            config::save(&config, &self.config_path)
                .context("no se pudo guardar la configuración")?;
            config.clone()
        };
        self.rebuild(&snapshot);
        Ok(())
    }

    /// Valores de un proveedor (config.toml + Administrador de credenciales), para el formulario.
    pub fn provider_values(
        &self,
        schema: &tikray_core::settings_schema::SettingsSchema,
        provider_id: &str,
    ) -> anyhow::Result<SettingsValues> {
        let config = self.config();
        Ok(tikray_storage::load_settings(
            schema,
            provider_id,
            &config,
            self.secrets.as_ref(),
        )?)
    }

    /// Guarda los valores de un proveedor. Un secreto en blanco conserva el guardado.
    pub fn save_provider_values(
        &self,
        schema: &tikray_core::settings_schema::SettingsSchema,
        provider_id: &str,
        values: &SettingsValues,
    ) -> anyhow::Result<()> {
        let snapshot = {
            let mut config = self.config.lock().unwrap_or_else(PoisonError::into_inner);
            tikray_storage::save_settings(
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
        tikray_storage::clear_secret(self.secrets.as_ref(), provider_id, key)?;
        let snapshot = self.config();
        self.rebuild(&snapshot);
        Ok(())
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

    pub fn ocr(&self) -> Arc<dyn OcrProvider> {
        self.ocr.clone()
    }

    pub fn audio(&self) -> Arc<dyn AudioOutput> {
        self.audio.clone()
    }

    /// Lee `text` en voz alta con la voz configurada; si falla, con la de Windows. `on_done`
    /// recibe `Err` con un mensaje para mostrar. Corta lo que estuviera sonando.
    pub fn speak(
        &self,
        text: String,
        lang: Option<Lang>,
        on_done: impl FnOnce(Result<(), String>) + Send + 'static,
    ) {
        self.audio.stop();
        let primary = self
            .tts
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let audio = self.audio.clone();
        self.runtime.spawn(async move {
            let lang = lang.or_else(|| tikray_core::detect::detect(&text));
            let mut result = Err(ProviderError::Config("no hay voz configurada".into()));
            if let Some(provider) = &primary {
                result = provider.synthesize(&text, lang).await;
            }
            if let Err(error) = &result {
                eprintln!("[voz] {error}; se prueba con la voz de Windows");
                let fallback = (registry::WINDOWS_SPEECH.build)(&SettingsValues::default());
                if let Ok(fallback) = fallback {
                    result = fallback.synthesize(&text, lang).await;
                }
            }
            on_done(
                result
                    .and_then(|speech| audio.play(&speech))
                    .map_err(|error| error.to_string()),
            );
        });
    }

    /// Guarda una traducción en el historial, sin bloquear. `results` va en el orden de las
    /// tarjetas: `Ok(texto)` o `Err(mensaje)`.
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
                        Err(message) => HistoryOutcome::Failed(message),
                    },
                })
                .collect(),
            is_favorite: false,
        };
        self.runtime.spawn_blocking(move || {
            if let Err(error) = history.add(&entry) {
                eprintln!("[historial] {error}");
            }
        });
    }

    pub fn history(&self) -> Option<Arc<History>> {
        self.history.clone()
    }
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
            eprintln!("[proveedores] «{id}» no está en este binario; se ignora");
            continue;
        };
        let built = load_values(&descriptor.settings_schema, id, config, secrets)
            .and_then(|values| (descriptor.build)(&values));
        match built {
            Ok(provider) => providers.push(provider),
            Err(error) => {
                eprintln!("[proveedores] {id}: {error}");
                broken.push(BrokenProvider {
                    id: id.clone(),
                    display_name: descriptor.display_name.to_owned(),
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

fn build_tts(config: &AppConfig, secrets: &dyn SecretStore) -> Option<Arc<dyn TtsProvider>> {
    let descriptor = registry::find_tts(&config.tts_provider).unwrap_or(registry::WINDOWS_SPEECH);
    load_values(&descriptor.settings_schema, descriptor.id, config, secrets)
        .and_then(|values| (descriptor.build)(&values))
        .map_err(|error| eprintln!("[voz] {}: {error}", descriptor.id))
        .ok()
}

fn load_values(
    schema: &fn() -> tikray_core::settings_schema::SettingsSchema,
    id: &str,
    config: &AppConfig,
    secrets: &dyn SecretStore,
) -> Result<SettingsValues, ProviderError> {
    let mut values = tikray_storage::load_settings(&schema(), id, config, secrets)
        .map_err(|error| ProviderError::Config(error.to_string()))?;
    if let Some(proxy) = &config.proxy {
        values.set("proxy_url", SettingValue::Text(proxy.clone()));
    }
    Ok(values)
}
