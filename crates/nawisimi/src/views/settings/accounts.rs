//! Cuentas del servicio compatible con OpenAI en Configuración (decisión 0016): la lista, las
//! plantillas, el borrador, guardar, usar, eliminar y «Buscar modelos».
//!
//! El formulario es el mismo de los demás servicios; su `provider_id` es el id de la cuenta.

use std::rc::Rc;

use nawisimi_core::ProviderError;
use nawisimi_core::settings_schema::{SettingsSchema, SettingsValues};
use nawisimi_providers::openai_templates::{OpenAiTemplate, TEMPLATES, find_template};
use nawisimi_storage::{AppConfig, ConfigValue, ProviderAccount};
use slint::{Model, ModelRc, SharedString, VecModel};

use super::{
    FieldState, FormState, Input, SettingsView, State, VIEW, save_failed, split_host_port,
    validate_url, with_view,
};
use crate::app;
use crate::i18n::{self, tr, tr_args};
use crate::registry;
use crate::ui::{AccountNameRow, AccountRow, ModelSearch, TemplateRow};
use crate::views::main_window;

/// El servicio que tiene cuentas.
pub(super) const SERVICE: &str = registry::ACCOUNTS_SERVICE.id;

/// Ningún proveedor tiene el id vacío: con él, buscar modelos desde un borrador no puede usar una
/// clave guardada.
const NO_SAVED_KEY: &str = "";

const URL_KEY: &str = "base_url";
const API_KEY: &str = "api_key";
const MODEL_KEY: &str = "model";

/// La cuenta que muestra el formulario.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Editing {
    Saved(String),
    /// Sale de una plantilla; nada se guarda hasta «Guardar».
    Draft(&'static OpenAiTemplate),
}

#[derive(Default)]
enum Search {
    #[default]
    Closed,
    Loading,
    Failed(String),
    Done(Vec<String>),
}

/// Estado de la parte de cuentas de la página.
#[derive(Default)]
pub(super) struct AccountsPage {
    /// `None` en los demás servicios y mientras no haya ninguna cuenta.
    editing: Option<Editing>,
    /// Se está eligiendo una plantilla.
    picking: bool,
    /// Lo escrito en «Nombre de la cuenta».
    name: String,
    saved_name: String,
    name_error: String,
    /// Crece con cada búsqueda y cuando deja de interesar: así se descarta un resultado viejo.
    generation: u64,
    search: Search,
    filter: String,
}

impl AccountsPage {
    /// Olvida la cuenta en edición, con lo no guardado y la búsqueda en curso.
    pub(super) fn reset(&mut self) {
        *self = Self {
            generation: self.generation + 1,
            ..Self::default()
        };
    }

    pub(super) fn is_picking(&self) -> bool {
        self.picking
    }

    pub(super) fn is_draft(&self) -> bool {
        matches!(self.editing, Some(Editing::Draft(_)))
    }

    /// El campo «Nombre de la cuenta»; `None` si no hay una cuenta en edición.
    pub(super) fn name_row(&self) -> Option<AccountNameRow> {
        self.editing.as_ref().map(|_| AccountNameRow {
            text: self.name.as_str().into(),
            error: self.name_error.as_str().into(),
        })
    }

    /// Empieza una búsqueda y devuelve el número con el que se reconoce su resultado.
    fn new_search(&mut self) -> u64 {
        self.generation += 1;
        self.search = Search::Loading;
        self.filter.clear();
        self.generation
    }

    fn close_search(&mut self) {
        self.generation += 1;
        self.search = Search::Closed;
        self.filter.clear();
    }

    /// Recibe el resultado de la búsqueda `generation`; `false` si ya no interesa.
    fn finish_search(
        &mut self,
        generation: u64,
        result: Result<Vec<String>, ProviderError>,
    ) -> bool {
        let is_current = generation == self.generation && matches!(self.search, Search::Loading);
        if is_current {
            self.search = match result {
                Ok(models) => Search::Done(models),
                Err(error) => Search::Failed(i18n::error_text(&error)),
            };
        }
        is_current
    }
}

// ---------------------------------------------------------------------------------------------
// Lógica pura
// ---------------------------------------------------------------------------------------------

impl FormState {
    fn field_mut(&mut self, key: &str) -> Option<&mut FieldState> {
        self.fields.iter_mut().find(|field| field.key == key)
    }

    /// Lo escrito en un campo de texto, sin los espacios de los bordes.
    fn typed(&self, key: &str) -> &str {
        self.text_of(key, |field| &field.input)
    }

    /// Como [`Self::typed`], con lo último guardado.
    fn saved(&self, key: &str) -> &str {
        self.text_of(key, |field| &field.saved)
    }

    fn text_of(&self, key: &str, value: impl Fn(&FieldState) -> &Input) -> &str {
        self.fields
            .iter()
            .find(|field| field.key == key)
            .and_then(|field| match value(field) {
                Input::Text(text) => Some(text.trim()),
                _ => None,
            })
            .unwrap_or_default()
    }

    /// `true` si la clave guardada quedaría unida a la dirección de otro servidor.
    fn moves_saved_key(&self) -> bool {
        let has_secret = self.fields.iter().any(|f| f.key == API_KEY && f.has_secret);
        let (url, saved_url) = (self.typed(URL_KEY), self.saved(URL_KEY));
        has_secret
            && self.typed(API_KEY).is_empty()
            && url != saved_url
            && !is_same_server(url, saved_url)
    }

    /// `true` si hay algo sin guardar.
    fn is_changed(&self) -> bool {
        self.fields.iter().any(|field| field.input != field.saved)
    }
}

/// Nombre de una plantilla en el idioma de la interfaz; los demás son marcas.
fn template_name(template: &OpenAiTemplate) -> String {
    match template.name {
        "Personalizado" => tr("Personalizado"),
        other => other.to_owned(),
    }
}

/// Nota de una plantilla en el idioma de la interfaz. Las notas vienen de otro crate: los textos
/// se repiten aquí porque son los que ve la prueba de traducciones.
fn template_note(note: &str) -> String {
    match note {
        "Gratis con límites." => tr("Gratis con límites."),
        "Gratis con límites. En el plan gratuito, Google puede usar los textos para mejorar sus productos." => {
            tr(
                "Gratis con límites. En el plan gratuito, Google puede usar los textos para mejorar sus productos.",
            )
        }
        "Gratis con límites. Pide una cuenta de GitHub." => {
            tr("Gratis con límites. Pide una cuenta de GitHub.")
        }
        "Prueba con crédito limitado. Pide un método de pago." => {
            tr("Prueba con crédito limitado. Pide un método de pago.")
        }
        "De pago." => tr("De pago."),
        "Local, sin API key. Elige un modelo instalado." => {
            tr("Local, sin API key. Elige un modelo instalado.")
        }
        "Cualquier servidor compatible con OpenAI." => {
            tr("Cualquier servidor compatible con OpenAI.")
        }
        other => other.to_owned(),
    }
}

fn template_rows() -> Vec<TemplateRow> {
    TEMPLATES
        .iter()
        .map(|template| TemplateRow {
            name: template_name(template).into(),
            note: template_note(template.note).into(),
        })
        .collect()
}

/// «Groq», o «Groq 2», «Groq 3»… si ya hay una cuenta con ese nombre.
fn unique_name(base: &str, taken: &[&str]) -> String {
    let is_taken = |name: &str| {
        let name = name.to_lowercase();
        taken
            .iter()
            .any(|other| other.trim().to_lowercase() == name)
    };
    if !is_taken(base) {
        return base.to_owned();
    }
    (2..)
        .map(|number| format!("{base} {number}"))
        .find(|candidate| !is_taken(candidate))
        .unwrap_or_else(|| base.to_owned())
}

/// Los modelos que contienen `filter`, sin distinguir mayúsculas.
fn filter_models<'a>(models: &'a [String], filter: &str) -> Vec<&'a str> {
    let needle = filter.trim().to_lowercase();
    models
        .iter()
        .filter(|model| model.to_lowercase().contains(&needle))
        .map(String::as_str)
        .collect()
}

/// Esquema, servidor y puerto de una URL; `None` si no se puede saber con seguridad.
fn server_of(url: &str) -> Option<(String, String, u16)> {
    let url = url.trim();
    // El cliente HTTP lee `\` como `/` y quita saltos de línea: el servidor podría ser otro.
    if url
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return None;
    }
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let default_port = match scheme.as_str() {
        "http" => 80,
        "https" => 443,
        _ => return None,
    };
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.contains('@') {
        return None;
    }
    let (host, port) = split_host_port(authority).ok()?;
    if host.is_empty() {
        return None;
    }
    let port = match port {
        Some(port) => port.parse().ok()?,
        None => default_port,
    };
    Some((scheme, host.to_ascii_lowercase(), port))
}

/// `true` solo si ambas URL apuntan con seguridad al mismo esquema, servidor y puerto.
fn is_same_server(one: &str, other: &str) -> bool {
    server_of(one).is_some_and(|server| server_of(other) == Some(server))
}

/// Por qué no se pueden buscar modelos con lo escrito. `saved` lee lo guardado de la cuenta
/// (`None` en un borrador) y solo se consulta si haría falta la clave guardada: esta solo puede ir
/// al servidor con el que se guardó.
fn check_search(
    url: &str,
    typed_key: &str,
    saved: impl FnOnce() -> Result<Option<SettingsValues>, String>,
) -> Result<(), String> {
    if url.is_empty() {
        return Err(tr("Escribe primero la URL base."));
    }
    validate_url(url, &["http", "https"])?;
    if !typed_key.is_empty() {
        return Ok(());
    }
    let Some(saved) = saved()? else {
        return Ok(());
    };
    let saved_url = saved.text(URL_KEY).unwrap_or_default();
    if saved.text(API_KEY).is_some() && !is_same_server(url, saved_url) {
        return Err(tr(
            "La clave guardada es de otro servidor. Escribe la API key para buscar en este.",
        ));
    }
    Ok(())
}

/// Resultado de revisar una cuenta antes de guardarla.
struct AccountCheck {
    name_error: String,
    /// Los valores y las etiquetas de lo que falta completar; `None` si no se puede guardar.
    collected: Option<(SettingsValues, Vec<String>)>,
}

/// Como [`FormState::collect`], más lo que en una cuenta impide guardar: el nombre, la URL base y
/// la API key si la plantilla la exige o si la guardada es de otro servidor. Cada problema queda
/// marcado en su campo.
fn check_account(form: &mut FormState, name: &str, requires_key: bool) -> AccountCheck {
    let collected = form.collect();
    let name_error = if name.trim().is_empty() {
        tr("Falta completar este campo.")
    } else {
        String::new()
    };
    let mut is_blocked = !name_error.is_empty();
    // Con la URL vacía, el esquema pondría la de OpenAI y la clave se enviaría allí.
    if form.typed(URL_KEY).is_empty()
        && let Some(field) = form.field_mut(URL_KEY)
    {
        field.error = tr("Falta completar este campo.");
        is_blocked = true;
    }
    if requires_key
        && form.typed(API_KEY).is_empty()
        && let Some(field) = form.field_mut(API_KEY)
        && !field.has_secret
    {
        field.error = tr("Este proveedor necesita una API key.");
        is_blocked = true;
    }
    if form.moves_saved_key()
        && let Some(field) = form.field_mut(API_KEY)
    {
        field.error = tr(
            "La clave guardada es de otro servidor. Escribe la de este, o bórrala si no la necesita.",
        );
        is_blocked = true;
    }
    AccountCheck {
        name_error,
        collected: collected.filter(|_| !is_blocked),
    }
}

/// Un borrador completo queda en uso al guardar; incompleto, solo si es la única cuenta. Guardar
/// una cuenta que ya existe no cambia cuál está en uso.
fn activates_on_save(is_draft: bool, missing: &[String], account_count: usize) -> bool {
    is_draft && (missing.is_empty() || account_count == 0)
}

/// El formulario de un borrador: los valores de la plantilla sobre los del esquema.
fn draft_form(template: &OpenAiTemplate, schema: SettingsSchema) -> FormState {
    let values = SettingsValues::with_defaults(
        &schema,
        template
            .values()
            .iter()
            .map(|(key, value)| (key.to_owned(), value.clone())),
    );
    let mut form = FormState::new(NO_SAVED_KEY, String::new(), schema, &values);
    // Sin URL propia («Personalizado») el campo queda vacío: con la de OpenAI ya puesta, la clave
    // de otro servidor podría terminar allí.
    if template.base_url.is_empty()
        && let Some(field) = form.field_mut(URL_KEY)
    {
        field.input = Input::Text(String::new());
        field.saved = field.input.clone();
    }
    form
}

fn account<'a>(config: &'a AppConfig, id: &str) -> Option<&'a ProviderAccount> {
    config
        .accounts(SERVICE)
        .iter()
        .find(|account| account.id == id)
}

fn template_of(editing: &Editing, config: &AppConfig) -> Option<&'static OpenAiTemplate> {
    match editing {
        Editing::Draft(template) => Some(template),
        Editing::Saved(id) => find_template(account(config, id)?.template.as_deref()?),
    }
}

/// La plantilla de la cuenta, si `url` sigue siendo de su servidor: tras cambiarla, ni su página de
/// claves ni su exigencia de tener una valen ya.
fn template_in_use(
    editing: &Editing,
    config: &AppConfig,
    url: &str,
) -> Option<&'static OpenAiTemplate> {
    template_of(editing, config).filter(|template| is_same_server(url, template.base_url))
}

fn account_rows(config: &AppConfig, selected: Option<&str>) -> Vec<AccountRow> {
    let active = config.active_account(SERVICE).map(|a| a.id.as_str());
    config
        .accounts(SERVICE)
        .iter()
        .map(|account| {
            let model = config
                .provider_settings
                .get(&account.id)
                .and_then(|values| values.get(MODEL_KEY));
            AccountRow {
                name: account.name.as_str().into(),
                model: match model {
                    Some(ConfigValue::Text(model)) => model.as_str().into(),
                    _ => SharedString::new(),
                },
                active: active == Some(account.id.as_str()),
                selected: selected == Some(account.id.as_str()),
            }
        })
        .collect()
}

/// Pone `rows` en el modelo sin reemplazarlo: las filas que siguen conservan el foco.
fn sync_rows<T: Clone + PartialEq + 'static>(model: &VecModel<T>, rows: Vec<T>) {
    while model.row_count() > rows.len() {
        model.remove(model.row_count() - 1);
    }
    for (index, row) in rows.into_iter().enumerate() {
        match model.row_data(index) {
            Some(previous) if previous != row => model.set_row_data(index, row),
            None => model.push(row),
            _ => {}
        }
    }
}

fn accounts_schema() -> SettingsSchema {
    (registry::ACCOUNTS_SERVICE.settings_schema)()
}

/// Guarda la cuenta del formulario y devuelve su id.
fn store_account(
    schema: &SettingsSchema,
    editing: &Editing,
    name: &str,
    values: &SettingsValues,
    missing: &[String],
) -> anyhow::Result<String> {
    let config = app::core().config();
    let (id, template, is_draft) = match editing {
        Editing::Draft(template) => (
            app::new_account_id(&config, SERVICE),
            Some(template.id.to_owned()),
            true,
        ),
        Editing::Saved(id) => (
            id.clone(),
            account(&config, id).and_then(|a| a.template.clone()),
            false,
        ),
    };
    let activate = activates_on_save(is_draft, missing, config.accounts(SERVICE).len());
    let account = ProviderAccount {
        id: id.clone(),
        name: name.to_owned(),
        template,
    };
    app::core().save_account(schema, SERVICE, account, values, activate)?;
    Ok(id)
}

// ---------------------------------------------------------------------------------------------
// Ventana
// ---------------------------------------------------------------------------------------------

impl SettingsView {
    pub(super) fn connect_accounts(self: &Rc<Self>) {
        let ui = &self.ui;
        ui.set_accounts(self.accounts.clone().into());
        ui.set_models(self.models.clone().into());
        ui.set_templates(ModelRc::new(VecModel::from(template_rows())));
        let weak = Rc::downgrade(self);
        ui.on_select_account({
            let weak = weak.clone();
            move |index| with_view(&weak, |view| view.select_account(index))
        });
        ui.on_add_account({
            let weak = weak.clone();
            move || with_view(&weak, SettingsView::add_account)
        });
        ui.on_cancel_add({
            let weak = weak.clone();
            move || with_view(&weak, SettingsView::cancel_add)
        });
        ui.on_pick_template({
            let weak = weak.clone();
            move |index| with_view(&weak, |view| view.pick_template(index))
        });
        ui.on_cancel_draft({
            let weak = weak.clone();
            move || with_view(&weak, SettingsView::cancel_draft)
        });
        ui.on_account_name_edited({
            let weak = weak.clone();
            move |text| {
                with_view(&weak, |view| {
                    view.state.borrow_mut().accounts.name = text.to_string();
                });
            }
        });
        ui.on_use_account({
            let weak = weak.clone();
            move || with_view(&weak, SettingsView::use_account)
        });
        ui.on_delete_account({
            let weak = weak.clone();
            move || with_view(&weak, SettingsView::delete_account)
        });
        ui.on_search_models({
            let weak = weak.clone();
            move || with_view(&weak, SettingsView::search_models)
        });
        ui.on_filter_models({
            let weak = weak.clone();
            move |text| with_view(&weak, |view| view.filter_model_list(text.as_str()))
        });
        ui.on_close_search(move || {
            with_view(&weak, |view| {
                view.state.borrow_mut().accounts.close_search();
                view.show_search();
            });
        });
    }

    /// Página del servicio con cuentas: muestra la que está en uso o, sin ninguna, las plantillas.
    pub(super) fn open_accounts(&self) {
        let active = app::core()
            .config()
            .active_account(SERVICE)
            .map(|a| a.id.clone());
        self.edit_account(active);
    }

    /// Muestra en el formulario lo guardado de una cuenta; `None` abre las plantillas. Lo no
    /// guardado se descarta.
    fn edit_account(&self, account_id: Option<String>) {
        let schema = accounts_schema();
        let config = app::core().config();
        let mut form = None;
        let mut message = None;
        if let Some(id) = &account_id {
            match app::core().provider_values(&schema, id) {
                Ok(values) => form = Some(FormState::new(id, String::new(), schema, &values)),
                // Sin formulario: guardar uno con los valores por defecto pisaría la cuenta, y su
                // clave iría al servidor de OpenAI.
                Err(error) => {
                    message = Some((
                        tr_args("No se pudo leer lo guardado: {}", &[&format!("{error:#}")]),
                        true,
                    ));
                }
            }
        }
        {
            let mut state = self.state.borrow_mut();
            state.accounts.reset();
            state.accounts.picking = account_id.is_none();
            if let Some(id) = account_id {
                let name = account(&config, &id)
                    .map(|a| a.name.clone())
                    .unwrap_or_default();
                state.accounts.saved_name.clone_from(&name);
                state.accounts.name = name;
                state.accounts.editing = Some(Editing::Saved(id));
            }
            state.form = form;
            state.form_message = message;
        }
        self.show_accounts_page();
    }

    /// Vuelve a escribir toda la página: cambió la cuenta del formulario o el modo.
    fn show_accounts_page(&self) {
        self.ui.set_confirm_delete(false);
        self.ui.set_key_link_failed(false);
        self.show_accounts();
        self.show_form();
        self.show_search();
    }

    /// Pasa a la ventana la lista de cuentas y en qué modo está la página. No toca los campos, así
    /// que no les quita el foco.
    pub(super) fn show_accounts(&self) {
        let config = app::core().config();
        let state = self.state.borrow();
        let page = &state.accounts;
        let selected = match &page.editing {
            Some(Editing::Saved(id)) => Some(id.as_str()),
            _ => None,
        };
        sync_rows(&self.accounts, account_rows(&config, selected));
        self.ui
            .set_accounts_page(state.selected.as_deref() == Some(SERVICE));
        self.ui.set_picking_template(page.picking);
        self.ui.set_account_draft(page.is_draft());
        let active = config.active_account(SERVICE).map(|a| a.id.as_str());
        self.ui
            .set_account_in_use(selected.is_some() && selected == active);
        self.ui
            .set_account_saved_name(page.saved_name.as_str().into());
        let key_url = page
            .editing
            .as_ref()
            .zip(state.form.as_ref())
            .and_then(|(editing, form)| template_in_use(editing, &config, form.typed(URL_KEY)))
            .and_then(|template| template.api_key_url);
        self.ui.set_api_key_url(key_url.unwrap_or_default().into());
    }

    /// Vuelve a escribir los textos de las cuentas que arma Rust, tras cambiar de idioma.
    pub(super) fn refresh_accounts_language(&self) {
        self.ui
            .set_templates(ModelRc::new(VecModel::from(template_rows())));
        {
            let mut state = self.state.borrow_mut();
            state.accounts.name_error.clear();
            // Un error de búsqueda está escrito en el idioma anterior.
            if matches!(state.accounts.search, Search::Failed(_)) {
                state.accounts.close_search();
            }
        }
        self.show_accounts();
        self.show_search();
    }

    /// Lleva el foco a la fila de la cuenta elegida o, si no hay, a la primera plantilla. Un
    /// borrador no tiene fila: va al nombre.
    fn request_focus(&self) {
        let is_draft = self.state.borrow().accounts.is_draft();
        if is_draft {
            self.ui.set_focus_name(true);
        } else {
            self.ui.set_restore_focus(true);
        }
    }

    fn select_account(&self, index: i32) {
        let config = app::core().config();
        let Some(id) = usize::try_from(index)
            .ok()
            .and_then(|index| config.accounts(SERVICE).get(index))
            .map(|a| a.id.clone())
        else {
            return;
        };
        let (is_open, is_picking) = {
            let state = self.state.borrow();
            let editing = state.accounts.editing.as_ref();
            (
                editing == Some(&Editing::Saved(id.clone())),
                state.accounts.picking,
            )
        };
        if !is_open {
            self.edit_account(Some(id));
        } else if is_picking {
            // Ya era la del formulario: se conserva lo escrito.
            self.cancel_add();
        }
    }

    fn add_account(&self) {
        {
            let mut state = self.state.borrow_mut();
            state.accounts.picking = true;
            state.accounts.close_search();
            state.form_message = None;
        }
        self.ui.set_restore_focus(true);
        self.show_accounts_page();
    }

    /// Cierra las plantillas y vuelve a lo que había, con lo escrito.
    fn cancel_add(&self) {
        self.state.borrow_mut().accounts.picking = false;
        self.request_focus();
        self.show_accounts_page();
    }

    fn pick_template(&self, index: i32) {
        let Some(template) = usize::try_from(index)
            .ok()
            .and_then(|index| TEMPLATES.get(index))
        else {
            return;
        };
        let config = app::core().config();
        let taken: Vec<&str> = config
            .accounts(SERVICE)
            .iter()
            .map(|a| a.name.as_str())
            .collect();
        let name = unique_name(&template_name(template), &taken);
        {
            let mut state = self.state.borrow_mut();
            state.accounts.reset();
            state.accounts.saved_name.clone_from(&name);
            state.accounts.name = name;
            state.accounts.editing = Some(Editing::Draft(template));
            state.form = Some(draft_form(template, accounts_schema()));
            state.form_message = None;
        }
        self.ui.set_focus_name(true);
        self.show_accounts_page();
    }

    /// Vuelve a la cuenta en uso o, sin ninguna, a las plantillas.
    fn cancel_draft(&self) {
        self.ui.set_restore_focus(true);
        self.open_accounts();
    }

    pub(super) fn save_account(&self) {
        let outcome = {
            let mut state = self.state.borrow_mut();
            let State { form, accounts, .. } = &mut *state;
            let (Some(form), Some(editing)) = (form.as_mut(), accounts.editing.clone()) else {
                return;
            };
            let requires_key =
                template_in_use(&editing, &app::core().config(), form.typed(URL_KEY))
                    .is_some_and(|template| template.requires_api_key);
            let check = check_account(form, &accounts.name, requires_key);
            accounts.name_error = check.name_error;
            match check.collected {
                None => Err(tr("Revisa los campos marcados.")),
                Some((values, missing)) => {
                    let name = accounts.name.trim().to_owned();
                    match store_account(&form.schema, &editing, &name, &values, &missing) {
                        Ok(id) => {
                            // Un borrador pasa a ser una cuenta guardada.
                            form.provider_id.clone_from(&id);
                            accounts.editing = Some(Editing::Saved(id));
                            accounts.saved_name.clone_from(&name);
                            accounts.name = name;
                            accounts.close_search();
                            Ok(missing)
                        }
                        Err(error) => Err(save_failed(&error)),
                    }
                }
            }
        };
        match outcome {
            Ok(missing) => {
                self.finish_form_save();
                if missing.is_empty() {
                    self.set_form_message(&tr("Guardado."), false);
                } else {
                    self.set_form_message(
                        &tr_args("Guardado. Falta completar: {}.", &[&missing.join(", ")]),
                        true,
                    );
                }
                main_window::config_changed();
            }
            Err(message) => self.set_form_message(&message, true),
        }
        self.show_accounts();
        self.show_form();
        self.show_search();
        self.refresh_services();
    }

    /// Pone en uso la cuenta del formulario. Lo escrito sin guardar se queda en pantalla.
    fn use_account(&self) {
        let (id, name, has_changes) = {
            let state = self.state.borrow();
            let page = &state.accounts;
            let Some(Editing::Saved(id)) = &page.editing else {
                return;
            };
            let has_changes = page.name != page.saved_name
                || state.form.as_ref().is_some_and(FormState::is_changed);
            (id.clone(), page.saved_name.clone(), has_changes)
        };
        match app::core().activate_account(SERVICE, &id) {
            Ok(()) => {
                let message = if has_changes {
                    tr_args(
                        "Ahora se usa «{}» con lo último guardado. Los cambios en pantalla siguen sin guardar.",
                        &[&name],
                    )
                } else {
                    tr_args("Ahora se usa «{}».", &[&name])
                };
                self.set_form_message(&message, false);
                main_window::config_changed();
            }
            Err(error) => self.set_form_message(&save_failed(&error), true),
        }
        // El botón desaparece: el foco pasa a la fila de la cuenta.
        self.ui.set_restore_focus(true);
        self.show_accounts();
        self.show_message();
        self.refresh_services();
    }

    fn delete_account(&self) {
        let editing = self.state.borrow().accounts.editing.clone();
        let Some(Editing::Saved(id)) = editing else {
            return;
        };
        let result = app::core().remove_account(&accounts_schema(), SERVICE, &id);
        // Si falló y la cuenta sigue, el formulario queda como estaba.
        if account(&app::core().config(), &id).is_none() {
            self.open_accounts();
            main_window::config_changed();
        } else {
            self.ui.set_confirm_delete(false);
        }
        match result {
            Ok(()) => self.set_form_message(&tr("Cuenta eliminada."), false),
            Err(error) => self.set_form_message(
                &tr_args("No se pudo borrar: {}", &[&format!("{error:#}")]),
                true,
            ),
        }
        self.ui.set_restore_focus(true);
        self.show_accounts();
        self.show_message();
        self.refresh_services();
    }

    // --- Buscar modelos -------------------------------------------------------------------

    fn search_models(&self) {
        let (url, key, saved_id) = {
            let state = self.state.borrow();
            let Some(form) = &state.form else { return };
            let saved_id = match &state.accounts.editing {
                Some(Editing::Saved(id)) => Some(id.clone()),
                Some(Editing::Draft(_)) => None,
                None => return,
            };
            (
                form.typed(URL_KEY).to_owned(),
                form.typed(API_KEY).to_owned(),
                saved_id,
            )
        };
        let generation = self.state.borrow_mut().accounts.new_search();
        let checked = check_search(&url, &key, || {
            saved_id
                .as_deref()
                .map(|id| app::core().provider_values(&accounts_schema(), id))
                .transpose()
                .map_err(|error| {
                    tr_args("No se pudo leer lo guardado: {}", &[&format!("{error:#}")])
                })
        });
        if let Err(message) = checked {
            self.state.borrow_mut().accounts.search = Search::Failed(message);
            self.show_search();
            return;
        }
        self.show_search();
        let account_id = saved_id.as_deref().unwrap_or(NO_SAVED_KEY);
        app::core().list_models(url, key, account_id, move |result| {
            // Si el bucle de eventos ya terminó, la app se está cerrando.
            let _ = slint::invoke_from_event_loop(move || {
                let view = VIEW.with(|cell| cell.borrow().clone());
                if let Some(view) = view {
                    view.models_found(generation, result);
                }
            });
        });
    }

    fn models_found(&self, generation: u64, result: Result<Vec<String>, ProviderError>) {
        let is_current = self
            .state
            .borrow_mut()
            .accounts
            .finish_search(generation, result);
        if is_current {
            self.show_search();
        }
    }

    /// Se editó un campo: si es la dirección o la clave, los modelos encontrados ya no valen.
    pub(super) fn field_changed(&self, index: usize) {
        let is_outdated = {
            let mut state = self.state.borrow_mut();
            let is_server_field = state
                .form
                .as_ref()
                .and_then(|form| form.fields.get(index))
                .is_some_and(|field| [URL_KEY, API_KEY].contains(&field.key));
            let page = &mut state.accounts;
            let is_outdated =
                is_server_field && page.editing.is_some() && !matches!(page.search, Search::Closed);
            if is_outdated {
                page.close_search();
            }
            is_outdated
        };
        if is_outdated {
            self.show_search();
        }
    }

    fn show_search(&self) {
        let state = self.state.borrow();
        let page = &state.accounts;
        let (kind, message, total) = match &page.search {
            Search::Closed => (ModelSearch::Closed, "", 0),
            Search::Loading => (ModelSearch::Loading, "", 0),
            Search::Failed(message) => (ModelSearch::Failed, message.as_str(), 0),
            Search::Done(models) => (ModelSearch::Done, "", models.len()),
        };
        self.ui
            .set_model_total(i32::try_from(total).unwrap_or(i32::MAX));
        self.ui.set_model_filter(page.filter.as_str().into());
        self.show_models(page);
        self.ui.set_search_message(message.into());
        self.ui.set_search_state(kind);
    }

    fn show_models(&self, page: &AccountsPage) {
        let rows: Vec<SharedString> = match &page.search {
            Search::Done(models) => filter_models(models, &page.filter)
                .into_iter()
                .map(SharedString::from)
                .collect(),
            _ => Vec::new(),
        };
        self.models.set_vec(rows);
    }

    fn filter_model_list(&self, text: &str) {
        let mut state = self.state.borrow_mut();
        state.accounts.filter = text.to_owned();
        self.show_models(&state.accounts);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::collections::BTreeMap;

    use nawisimi_core::settings_schema::SettingValue;
    use nawisimi_providers::openai_compat::DEFAULT_SYSTEM_PROMPT;
    use nawisimi_storage::ProviderAccounts;

    use super::*;
    use crate::i18n::UiLang;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    fn template(id: &str) -> &'static OpenAiTemplate {
        find_template(id).unwrap()
    }

    fn draft(id: &str) -> FormState {
        draft_form(template(id), accounts_schema())
    }

    fn set_text(form: &mut FormState, key: &str, value: &str) {
        form.field_mut(key).unwrap().input = Input::Text(value.to_owned());
    }

    fn error_of<'a>(form: &'a FormState, key: &str) -> &'a str {
        let field = form.fields.iter().find(|field| field.key == key);
        &field.unwrap().error
    }

    fn saved_values(url: &str, key: Option<&str>) -> SettingsValues {
        let mut values = SettingsValues::default();
        values.set(URL_KEY, SettingValue::Text(url.into()));
        if let Some(key) = key {
            values.set(API_KEY, SettingValue::Text(key.into()));
        }
        values
    }

    // --- nombre y filtro ---

    #[test]
    fn a_repeated_name_gets_the_next_free_number() {
        assert_eq!(unique_name("Groq", &[]), "Groq");
        assert_eq!(unique_name("Groq", &["OpenRouter"]), "Groq");
        assert_eq!(unique_name("Groq", &["groq"]), "Groq 2");
        assert_eq!(unique_name("Groq", &[" Groq ", "Groq 2"]), "Groq 3");
        assert_eq!(unique_name("Groq", &["Groq", "Groq 3"]), "Groq 2");
    }

    #[test]
    fn the_filter_ignores_case_and_outer_spaces() {
        let models = strings(&["google/Gemma-4:free", "openai/gpt-oss", "qwen"]);
        assert_eq!(filter_models(&models, ""), models);
        assert_eq!(filter_models(&models, " GEMMA "), ["google/Gemma-4:free"]);
        assert_eq!(filter_models(&models, "/g").len(), 2);
        assert!(filter_models(&models, "llama").is_empty());
        assert!(filter_models(&[], "a").is_empty());
    }

    // --- la clave guardada ---

    #[test]
    fn the_same_server_needs_scheme_host_and_port() {
        let saved = "https://api.example.com/v1";
        for url in [
            "https://api.example.com",
            " HTTPS://API.Example.com:443/otra/ruta?x=1 ",
            saved,
        ] {
            assert!(is_same_server(url, saved), "{url}");
        }
        assert!(is_same_server("http://[::1]:80/v1", "http://[::1]"));
        for url in [
            "http://api.example.com/v1",
            "https://api.example.com:8443/v1",
            "https://api.example.com.evil.test/v1",
            "https://evil.test/https://api.example.com",
            "https://usuario@api.example.com/v1",
            "https://api.example.com\\@evil.test/v1",
            "https://api.exam\nple.com/v1",
            "https://api.example.com:/v1",
            "api.example.com",
            "",
        ] {
            assert!(!is_same_server(url, saved), "{url}");
        }
        // Dos direcciones que no se entienden no son «el mismo servidor».
        assert!(!is_same_server("", ""));
    }

    #[test]
    fn a_saved_key_is_only_sent_to_its_own_server() {
        let saved = || {
            Ok(Some(saved_values(
                "https://uno.test/v1",
                Some("sk-guardada"),
            )))
        };
        assert_eq!(check_search("https://uno.test/v2", "", saved), Ok(()));
        for url in [
            "https://dos.test/v1",
            "http://uno.test/v1",
            "https://uno.test:8/v1",
        ] {
            let error = check_search(url, "", saved).unwrap_err();
            assert!(error.contains("otro servidor"), "{url}: {error}");
            assert!(!error.contains("sk-guardada"));
        }
        // Con la clave escrita, o en un borrador, la guardada no se usa: ni se lee.
        assert_eq!(
            check_search("https://dos.test/v1", "sk-escrita", || unreachable!()),
            Ok(())
        );
        assert_eq!(check_search("https://dos.test/v1", "", || Ok(None)), Ok(()));
        // Sin clave guardada no hay nada que proteger.
        let keyless = || Ok(Some(saved_values("https://uno.test/v1", None)));
        assert_eq!(check_search("https://dos.test/v1", "", keyless), Ok(()));
        // Si no se puede saber qué hay guardado, no se busca.
        assert_eq!(
            check_search("https://uno.test/v1", "", || Err("falla".into())),
            Err("falla".into())
        );
    }

    #[test]
    fn searching_needs_a_valid_url_and_errors_do_not_echo_it() {
        let error = check_search("", "sk", || unreachable!()).unwrap_err();
        assert!(error.contains("URL base"), "{error}");
        for url in ["sk-clave", "https://usuario:sk-clave@uno.test", "ftp://x"] {
            let error = check_search(url, "", || unreachable!()).unwrap_err();
            assert!(!error.contains("sk-clave"), "{error}");
        }
    }

    #[test]
    fn a_late_search_result_is_discarded() {
        let models = || Ok(strings(&["m"]));
        let mut page = AccountsPage::default();
        let first = page.new_search();
        let second = page.new_search();
        assert!(!page.finish_search(first, models()));
        assert!(page.finish_search(second, models()));
        assert!(matches!(&page.search, Search::Done(found) if found == &["m"]));

        let closed = page.new_search();
        page.close_search();
        assert!(!page.finish_search(closed, models()));
        assert!(matches!(page.search, Search::Closed));

        let other_account = page.new_search();
        page.reset();
        assert!(!page.finish_search(other_account, models()));

        let failing = page.new_search();
        assert!(page.finish_search(failing, Err(ProviderError::Auth)));
        assert!(matches!(&page.search, Search::Failed(text) if text.contains("API key")));
    }

    // --- borrador y guardado ---

    #[test]
    fn a_draft_is_filled_with_the_template_over_the_schema_defaults() {
        let groq = draft("groq");
        assert_eq!(groq.typed(URL_KEY), template("groq").base_url);
        assert_eq!(groq.typed(MODEL_KEY), template("groq").model);
        assert_eq!(groq.typed("extra_body"), template("groq").extra_body);
        assert_eq!(groq.typed(API_KEY), "");
        assert_eq!(groq.provider_id, NO_SAVED_KEY);
        assert!(!groq.is_changed());
        assert!(groq.fields.iter().all(|field| !field.has_secret));
        // Lo que la plantilla no trae sale del esquema.
        assert_eq!(groq.typed("system_prompt"), DEFAULT_SYSTEM_PROMPT);

        let custom = draft("custom");
        assert_eq!(custom.typed(URL_KEY), "");
        assert_eq!(custom.typed(MODEL_KEY), "");
        assert!(!custom.is_changed());
    }

    #[test]
    fn a_complete_account_can_be_saved() {
        let mut form = draft("groq");
        set_text(&mut form, API_KEY, "sk-nueva");
        assert!(form.is_changed());
        let check = check_account(&mut form, "Groq", true);
        assert_eq!(check.name_error, "");
        let (values, missing) = check.collected.unwrap();
        assert!(missing.is_empty(), "{missing:?}");
        assert_eq!(values.text(API_KEY), Some("sk-nueva"));
    }

    #[test]
    fn a_blank_name_or_url_or_a_required_key_block_saving() {
        let mut form = draft("groq");
        let check = check_account(&mut form, "  ", true);
        assert!(check.collected.is_none());
        assert_ne!(check.name_error, "");
        assert!(error_of(&form, API_KEY).contains("API key"));
        assert_eq!(error_of(&form, URL_KEY), "");

        // La URL vacía no se reemplaza por la de OpenAI.
        let mut form = draft("custom");
        set_text(&mut form, URL_KEY, "  ");
        set_text(&mut form, API_KEY, "sk");
        let check = check_account(&mut form, "Mío", false);
        assert!(check.collected.is_none());
        assert_ne!(error_of(&form, URL_KEY), "");

        // Con la clave ya guardada no hace falta escribirla.
        let mut form = draft("groq");
        form.field_mut(API_KEY).unwrap().has_secret = true;
        assert!(check_account(&mut form, "Groq", true).collected.is_some());
    }

    #[test]
    fn a_saved_key_cannot_move_to_another_server() {
        let with_saved_key = || {
            let mut form = draft("groq");
            form.field_mut(API_KEY).unwrap().has_secret = true;
            form
        };
        for url in ["https://otro.test/v1", "http://api.groq.com/openai/v1"] {
            let mut form = with_saved_key();
            set_text(&mut form, URL_KEY, url);
            assert!(check_account(&mut form, "Groq", false).collected.is_none());
            assert!(error_of(&form, API_KEY).contains("otro servidor"), "{url}");
            // Con la clave del servidor nuevo sí se puede.
            set_text(&mut form, API_KEY, "sk-nueva");
            assert!(check_account(&mut form, "Groq", false).collected.is_some());
        }
        // Otra ruta del mismo servidor.
        let mut form = with_saved_key();
        set_text(&mut form, URL_KEY, "https://api.groq.com/v2");
        assert!(check_account(&mut form, "Groq", true).collected.is_some());
    }

    #[test]
    fn a_template_stops_applying_when_the_server_changes() {
        let config = AppConfig::default();
        let editing = Editing::Draft(template("groq"));
        let at = |url| template_in_use(&editing, &config, url).map(|t| t.id);
        assert_eq!(at("https://api.groq.com/openai/v1/"), Some("groq"));
        assert_eq!(at("http://localhost:11434/v1"), None);
        assert_eq!(at(""), None);
    }

    #[test]
    fn other_missing_data_is_reported_without_blocking() {
        let mut form = draft("ollama");
        let check = check_account(&mut form, "Ollama", false);
        let (_, missing) = check.collected.unwrap();
        assert_eq!(missing.len(), 1, "{missing:?}");
        assert_ne!(error_of(&form, MODEL_KEY), "");
    }

    #[test]
    fn a_new_account_is_activated_when_it_is_complete_or_the_only_one() {
        let missing = strings(&["Modelo"]);
        assert!(activates_on_save(true, &[], 3));
        assert!(!activates_on_save(true, &missing, 1));
        assert!(activates_on_save(true, &missing, 0));
        assert!(!activates_on_save(false, &[], 3));
    }

    // --- textos y lista ---

    #[test]
    fn every_template_note_and_name_has_a_translation() {
        for template in &TEMPLATES {
            assert_eq!(template_note(template.note), template.note);
            assert_eq!(template_name(template), template.name);
            i18n::with_lang(UiLang::English, || {
                assert_ne!(
                    template_note(template.note),
                    template.note,
                    "falta la nota de {}",
                    template.id
                );
            });
        }
        i18n::with_lang(UiLang::English, || {
            assert_eq!(template_name(template("custom")), "Custom");
            assert_eq!(template_name(template("groq")), "Groq");
            assert_eq!(template_rows().len(), TEMPLATES.len());
        });
    }

    #[test]
    fn account_rows_show_the_model_the_one_in_use_and_the_selected_one() {
        let account = |id: &str, name: &str| ProviderAccount {
            id: id.into(),
            name: name.into(),
            template: None,
        };
        let mut config = AppConfig {
            provider_accounts: BTreeMap::from([(
                SERVICE.into(),
                ProviderAccounts {
                    active: "openai-compat-2".into(),
                    accounts: vec![account(SERVICE, "Uno"), account("openai-compat-2", "Dos")],
                },
            )]),
            ..AppConfig::default()
        };
        config.provider_settings.insert(
            SERVICE.into(),
            BTreeMap::from([(MODEL_KEY.into(), ConfigValue::Text("m1".into()))]),
        );
        let rows = account_rows(&config, Some(SERVICE));
        let shown: Vec<(&str, &str, bool, bool)> = rows
            .iter()
            .map(|row| {
                (
                    row.name.as_str(),
                    row.model.as_str(),
                    row.active,
                    row.selected,
                )
            })
            .collect();
        assert_eq!(
            shown,
            [("Uno", "m1", false, true), ("Dos", "", true, false)]
        );
    }

    #[test]
    fn syncing_rows_keeps_the_model() {
        let model = VecModel::from(vec![1, 2, 3]);
        sync_rows(&model, vec![1, 5]);
        assert_eq!(model.iter().collect::<Vec<_>>(), [1, 5]);
        sync_rows(&model, vec![1, 5, 7]);
        assert_eq!(model.iter().collect::<Vec<_>>(), [1, 5, 7]);
    }
}
