//! Ventana del historial: entradas recientes, búsqueda, favoritas, borrado y copia.
//!
//! SQLite es síncrono, así que cada consulta corre en `spawn_blocking` y el resultado vuelve al
//! hilo de la UI con `invoke_from_event_loop`. Cada consulta lleva un número de generación: si el
//! usuario sigue escribiendo, la respuesta de una búsqueda vieja se descarta.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use slint::{ComponentHandle, ModelRc, Timer, TimerMode, VecModel};
use tikray_storage::{HistoryEntry, HistoryOutcome};

use crate::app;
use crate::i18n::{tr, tr_args};
use crate::registry;
use crate::ui::{HistoryResultRow, HistoryRow, HistoryWindow};

/// Entradas que se cargan por consulta. Las más viejas se alcanzan con la búsqueda.
const LOAD_LIMIT: usize = 200;
/// Tope de caracteres de lo que se muestra de una entrada; el texto completo se copia entero.
const SOURCE_PREVIEW: (usize, usize) = (240, 3);
const RESULT_PREVIEW: (usize, usize) = (400, 6);
const NOTICE_DURATION: Duration = Duration::from_secs(2);

thread_local! {
    // Una sola ventana de historial: abrirla de nuevo la trae al frente.
    static VIEW: RefCell<Option<Rc<HistoryView>>> = const { RefCell::new(None) };
}

/// Abre la ventana del historial (o la trae al frente si ya está abierta).
pub fn open() {
    let view = VIEW.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            match HistoryView::new() {
                Ok(view) => *slot = Some(view),
                Err(error) => tracing::error!("no se pudo crear la ventana del historial: {error}"),
            }
        }
        slot.clone()
    });
    if let Some(view) = view {
        view.present();
    }
}

/// Actualiza el tema de la ventana si está abierta.
pub(super) fn refresh_theme() {
    let view = VIEW.with(|cell| cell.borrow().clone());
    if let Some(view) = view {
        view.ui
            .global::<crate::ui::Theme>()
            .set_dark(super::is_dark());
    }
}

/// Vuelve a escribir los textos de la ventana si está abierta (cambió el idioma de la interfaz).
/// Si está cerrada no hace falta: al abrirla se lee todo de nuevo.
pub(super) fn refresh_language() {
    with_view(|view| {
        if view.ui.window().is_visible() {
            view.reload();
        }
    });
}

fn with_view(action: impl FnOnce(&HistoryView)) {
    let view = VIEW.with(|cell| cell.borrow().clone());
    if let Some(view) = view {
        action(&view);
    }
}

struct State {
    /// Las entradas que muestra la ventana, en el mismo orden que sus filas.
    entries: Vec<HistoryEntry>,
    /// Número de la última consulta lanzada.
    generation: u64,
}

struct HistoryView {
    ui: HistoryWindow,
    state: RefCell<State>,
    notice_timer: Timer,
}

impl HistoryView {
    fn new() -> Result<Rc<Self>, slint::PlatformError> {
        let ui = HistoryWindow::new()?;
        ui.on_filter_changed(|| with_view(HistoryView::reload));
        ui.on_toggle_favorite(|index| with_view(|view| view.toggle_favorite(index)));
        ui.on_delete_entry(|index| with_view(|view| view.delete_entry(index)));
        ui.on_clear_all(|keep_favorites| with_view(|view| view.clear(keep_favorites)));
        ui.on_copy_result(|entry, result| with_view(|view| view.copy_result(entry, result)));
        Ok(Rc::new(Self {
            ui,
            state: RefCell::new(State {
                entries: Vec::new(),
                generation: 0,
            }),
            notice_timer: Timer::default(),
        }))
    }

    fn present(&self) {
        if !self.ui.window().is_visible() {
            self.ui.set_query("".into());
            self.ui.set_favorites_only(false);
            self.ui.set_confirm_clear(false);
            self.ui.set_notice("".into());
            self.reload();
        }
        self.ui
            .global::<crate::ui::Theme>()
            .set_dark(super::is_dark());
        if let Err(error) = super::settings::show_and_focus(&self.ui) {
            tracing::error!("no se pudo mostrar el historial: {error}");
        }
    }

    /// Vuelve a leer la lista según la búsqueda y el filtro actuales.
    fn reload(&self) {
        let Some(history) = app::core().history() else {
            self.show_entries(Vec::new());
            self.ui.set_empty_text(
                tr("El historial no está disponible: no se pudo abrir su archivo.").into(),
            );
            return;
        };
        let query = self.ui.get_query().to_string();
        let favorites_only = self.ui.get_favorites_only();
        let generation = {
            let mut state = self.state.borrow_mut();
            state.generation += 1;
            state.generation
        };
        app::core().runtime().spawn_blocking(move || {
            let result = if favorites_only {
                history
                    .favorites(LOAD_LIMIT * 5)
                    .map(|entries| filter_by_query(entries, &query))
            } else {
                history.search(&query, LOAD_LIMIT)
            };
            let result = result.map_err(|error| error.to_string());
            let _ = slint::invoke_from_event_loop(move || {
                with_view(|view| view.apply(generation, result));
            });
        });
    }

    fn apply(&self, generation: u64, result: Result<Vec<HistoryEntry>, String>) {
        if generation != self.state.borrow().generation {
            return;
        }
        match result {
            Ok(mut entries) => {
                entries.truncate(LOAD_LIMIT);
                let searching =
                    !self.ui.get_query().trim().is_empty() || self.ui.get_favorites_only();
                self.ui.set_empty_text(
                    if searching {
                        tr("No hay entradas que coincidan.")
                    } else {
                        tr("Todavía no hay traducciones guardadas.")
                    }
                    .into(),
                );
                self.show_entries(entries);
            }
            Err(message) => {
                self.show_entries(Vec::new());
                self.ui.set_empty_text(
                    tr_args("No se pudo leer el historial: {}", &[&message]).into(),
                );
            }
        }
    }

    fn show_entries(&self, entries: Vec<HistoryEntry>) {
        let now = now_millis();
        let rows: Vec<HistoryRow> = entries.iter().map(|entry| row_for(entry, now)).collect();
        self.state.borrow_mut().entries = entries;
        self.ui.set_rows(ModelRc::new(VecModel::from(rows)));
    }

    fn entry(&self, index: i32) -> Option<HistoryEntry> {
        let index = usize::try_from(index).ok()?;
        self.state.borrow().entries.get(index).cloned()
    }

    fn toggle_favorite(&self, index: i32) {
        let (Some(entry), Some(history)) = (self.entry(index), app::core().history()) else {
            return;
        };
        self.run_change(move || {
            history
                .set_favorite(entry.id, !entry.is_favorite)
                .map(|_| ())
        });
    }

    fn delete_entry(&self, index: i32) {
        let (Some(entry), Some(history)) = (self.entry(index), app::core().history()) else {
            return;
        };
        self.run_change(move || history.delete(entry.id).map(|_| ()));
    }

    fn clear(&self, keep_favorites: bool) {
        let Some(history) = app::core().history() else {
            return;
        };
        self.run_change(move || history.clear(keep_favorites).map(|_| ()));
    }

    /// Ejecuta un cambio en la base fuera del hilo de la UI y vuelve a leer la lista.
    fn run_change(
        &self,
        change: impl FnOnce() -> Result<(), tikray_storage::StorageError> + Send + 'static,
    ) {
        app::core().runtime().spawn_blocking(move || {
            let result = change().map_err(|error| error.to_string());
            let _ = slint::invoke_from_event_loop(move || {
                with_view(|view| {
                    if let Err(message) = result {
                        view.show_notice(&tr_args("No se pudo guardar el cambio: {}", &[&message]));
                    }
                    view.reload();
                });
            });
        });
    }

    fn copy_result(&self, entry: i32, result: i32) {
        let text = self.entry(entry).and_then(|entry| {
            let result = usize::try_from(result).ok()?;
            match &entry.results.get(result)?.outcome {
                HistoryOutcome::Translation(text) => Some(text.clone()),
                HistoryOutcome::Failed(_) => None,
            }
        });
        let Some(text) = text else { return };
        // `write_text` puede esperar hasta 200 ms si otra app tiene abierto el portapapeles.
        app::core().runtime().spawn_blocking(move || {
            let copied = tikray_platform_windows::clipboard::write_text(&text).is_ok();
            let _ = slint::invoke_from_event_loop(move || {
                with_view(|view| {
                    view.show_notice(&if copied {
                        tr("Copiado")
                    } else {
                        tr("No se pudo copiar al portapapeles.")
                    });
                });
            });
        });
    }

    /// Aviso breve sobre la lista; se borra solo.
    fn show_notice(&self, text: &str) {
        self.ui.set_notice(text.into());
        let weak = self.ui.as_weak();
        self.notice_timer
            .start(TimerMode::SingleShot, NOTICE_DURATION, move || {
                if let Some(ui) = weak.upgrade() {
                    ui.set_notice("".into());
                }
            });
    }
}

fn row_for(entry: &HistoryEntry, now_millis: i64) -> HistoryRow {
    let source_lang = entry.source_lang.map_or_else(
        || tr("Auto"),
        |lang| super::langs::lang_name(lang).to_owned(),
    );
    HistoryRow {
        languages: format!(
            "{source_lang} → {}",
            super::langs::lang_name(entry.target_lang)
        )
        .into(),
        when: format_when(entry.created_at, now_millis).into(),
        source: preview(&entry.source_text, SOURCE_PREVIEW.0, SOURCE_PREVIEW.1).into(),
        favorite: entry.is_favorite,
        results: ModelRc::new(VecModel::from(
            entry
                .results
                .iter()
                .map(|result| {
                    let (text, failed) = match &result.outcome {
                        HistoryOutcome::Translation(text) => (text.as_str(), false),
                        HistoryOutcome::Failed(message) => (message.as_str(), true),
                    };
                    HistoryResultRow {
                        service: service_name(&result.provider_id).into(),
                        text: preview(text, RESULT_PREVIEW.0, RESULT_PREVIEW.1).into(),
                        failed,
                    }
                })
                .collect::<Vec<_>>(),
        )),
    }
}

/// Nombre para mostrar de un servicio; si este binario ya no lo incluye, su id.
fn service_name(provider_id: &str) -> String {
    registry::find_translate(provider_id)
        .map_or(provider_id, |descriptor| descriptor.display_name)
        .to_owned()
}

/// Entradas cuyo original o alguna traducción contiene `query`, sin distinguir mayúsculas.
fn filter_by_query(entries: Vec<HistoryEntry>, query: &str) -> Vec<HistoryEntry> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return entries;
    }
    entries
        .into_iter()
        .filter(|entry| {
            entry.source_text.to_lowercase().contains(&query)
                || entry.results.iter().any(|result| match &result.outcome {
                    HistoryOutcome::Translation(text) => text.to_lowercase().contains(&query),
                    HistoryOutcome::Failed(_) => false,
                })
        })
        .collect()
}

/// Acorta `text` a `max_lines` líneas y `max_chars` caracteres para la lista, con «…» si recortó.
fn preview(text: &str, max_chars: usize, max_lines: usize) -> String {
    let text = text.trim();
    let mut out = String::new();
    let mut chars = 0;
    let mut cut = false;
    for (index, line) in text.lines().enumerate() {
        if index >= max_lines {
            cut = true;
            break;
        }
        if index > 0 {
            out.push('\n');
        }
        for ch in line.chars() {
            if chars >= max_chars {
                cut = true;
                break;
            }
            out.push(ch);
            chars += 1;
        }
        if cut {
            break;
        }
    }
    if cut {
        out.push('…');
    }
    out
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

/// Cuándo se guardó, en el idioma de la interfaz: «hace 5 min», «ayer»… Pasado un mes, la fecha.
///
/// La fecha va en UTC: sacar la hora local necesita una dependencia (o una API de Windows) que
/// esta ventana no tiene; para fechas de hace más de un mes la diferencia casi nunca importa.
fn format_when(created_millis: i64, now_millis: i64) -> String {
    const MINUTE: i64 = 60_000;
    const HOUR: i64 = 60 * MINUTE;
    const DAY: i64 = 24 * HOUR;
    let elapsed = now_millis.saturating_sub(created_millis);
    if elapsed < MINUTE {
        return tr("ahora");
    }
    if elapsed < HOUR {
        return tr_args("hace {} min", &[&(elapsed / MINUTE)]);
    }
    if elapsed < DAY {
        return tr_args("hace {} h", &[&(elapsed / HOUR)]);
    }
    if elapsed < 2 * DAY {
        return tr("ayer");
    }
    if elapsed < 30 * DAY {
        return tr_args("hace {} días", &[&(elapsed / DAY)]);
    }
    let (year, month, day) = civil_from_days(created_millis.div_euclid(DAY));
    // «20 dic 2026» y «20 Dec 2026»: en los dos idiomas el día va antes que el mes.
    format!("{day} {} {year}", month_abbreviation(month))
}

/// Mes abreviado (1–12) en el idioma de la interfaz.
fn month_abbreviation(month: i64) -> String {
    match month {
        1 => tr("ene"),
        2 => tr("feb"),
        3 => tr("mar"),
        4 => tr("abr"),
        5 => tr("may"),
        6 => tr("jun"),
        7 => tr("jul"),
        8 => tr("ago"),
        9 => tr("sep"),
        10 => tr("oct"),
        11 => tr("nov"),
        12 => tr("dic"),
        _ => "?".to_owned(),
    }
}

/// Año, mes (1–12) y día de un número de días desde 1970-01-01 (calendario gregoriano). Es el
/// algoritmo `civil_from_days` de Howard Hinnant.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use tikray_core::Lang;
    use tikray_storage::HistoryResult;

    use super::*;

    const MINUTE: i64 = 60_000;
    const HOUR: i64 = 60 * MINUTE;
    const DAY: i64 = 24 * HOUR;

    #[test]
    fn relative_times_are_in_spanish() {
        let now = 1_000 * DAY;
        assert_eq!(format_when(now - 10_000, now), "ahora");
        assert_eq!(format_when(now - 5 * MINUTE, now), "hace 5 min");
        assert_eq!(format_when(now - 3 * HOUR, now), "hace 3 h");
        assert_eq!(format_when(now - 30 * HOUR, now), "ayer");
        assert_eq!(format_when(now - 5 * DAY, now), "hace 5 días");
        // Un reloj atrasado no produce tiempos negativos.
        assert_eq!(format_when(now + HOUR, now), "ahora");
    }

    #[test]
    fn relative_times_follow_the_interface_language() {
        crate::i18n::with_lang(crate::i18n::UiLang::English, || {
            let now = 1_000 * DAY;
            assert_eq!(format_when(now - 10_000, now), "now");
            assert_eq!(format_when(now - 5 * MINUTE, now), "5 min ago");
            assert_eq!(format_when(now - 3 * HOUR, now), "3 h ago");
            assert_eq!(format_when(now - 30 * HOUR, now), "yesterday");
            assert_eq!(format_when(now - 5 * DAY, now), "5 days ago");
            let created = 20_807 * DAY + 5 * HOUR;
            assert_eq!(format_when(created, created + 40 * DAY), "20 Dec 2026");
        });
    }

    #[test]
    fn every_month_has_an_abbreviation() {
        for month in 1..=12 {
            assert_ne!(month_abbreviation(month), "?", "{month}");
        }
        assert_eq!(month_abbreviation(13), "?");
    }

    #[test]
    fn old_entries_show_their_date() {
        // 2026-12-20 00:00 UTC = día 20_807 desde 1970.
        let created = 20_807 * DAY + 5 * HOUR;
        assert_eq!(format_when(created, created + 40 * DAY), "20 dic 2026");
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_782), (2024, 2, 29));
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
    }

    #[test]
    fn preview_cuts_by_lines_and_characters() {
        assert_eq!(preview("hola", 10, 3), "hola");
        assert_eq!(preview("  hola \n", 10, 3), "hola");
        assert_eq!(preview("abcdefghij", 4, 3), "abcd…");
        assert_eq!(preview("a\nb\nc\nd", 100, 3), "a\nb\nc…");
        assert_eq!(preview("ñandú á", 3, 3), "ñan…");
        assert_eq!(preview("", 10, 3), "");
    }

    fn entry(source: &str, translation: &str, error: &str) -> HistoryEntry {
        HistoryEntry {
            id: 1,
            created_at: 0,
            source_text: source.to_owned(),
            source_lang: Some(Lang::English),
            target_lang: Lang::Spanish,
            results: vec![
                HistoryResult {
                    provider_id: "a".to_owned(),
                    outcome: HistoryOutcome::Translation(translation.to_owned()),
                },
                HistoryResult {
                    provider_id: "b".to_owned(),
                    outcome: HistoryOutcome::Failed(error.to_owned()),
                },
            ],
            is_favorite: true,
        }
    }

    #[test]
    fn query_filter_checks_source_and_translations_but_not_errors() {
        let entries = vec![entry("Hello world", "Hola mundo", "sin red")];
        assert_eq!(filter_by_query(entries.clone(), "").len(), 1);
        assert_eq!(filter_by_query(entries.clone(), "WORLD").len(), 1);
        assert_eq!(filter_by_query(entries.clone(), " mundo ").len(), 1);
        assert_eq!(filter_by_query(entries.clone(), "sin red").len(), 0);
        assert_eq!(filter_by_query(entries, "adiós").len(), 0);
    }

    #[test]
    fn rows_show_languages_and_failures() {
        let row = row_for(&entry("Hello", "Hola", "sin red"), 0);
        assert_eq!(row.languages.as_str(), "Inglés → Español");
        crate::i18n::with_lang(crate::i18n::UiLang::English, || {
            let row = row_for(&entry("Hello", "Hola", "sin red"), 0);
            assert_eq!(row.languages.as_str(), "English → Spanish");
        });
        assert!(row.favorite);
        assert_eq!(slint::Model::row_count(&row.results), 2);
        let failed = slint::Model::row_data(&row.results, 1);
        assert_eq!(failed.map(|result| result.failed), Some(true));
    }
}
