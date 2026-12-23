//! Historial de traducciones en SQLite (`%APPDATA%\nawisimi\history.sqlite3`).
//!
//! La API es síncrona: la app la llama con `spawn_blocking`. `History` es `Send + Sync` (la
//! conexión va detrás de un `Mutex`), así que se comparte con un `Arc<History>`.
//!
//! Lo que el usuario traduce es privado: ningún `Debug` de este módulo muestra los textos.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nawisimi_core::Lang;
use rusqlite::functions::FunctionFlags;
use rusqlite::{Connection, Row, Transaction, params};

use crate::StorageError;
use crate::migrations;
use crate::paths::app_dir;

/// Entradas no favoritas que se conservan. Al pasarse, se borran las más viejas. Las favoritas no
/// cuentan para el límite: marcar muchas no desplaza a las demás entradas.
pub const MAX_HISTORY_ENTRIES: usize = 2000;

const FILE_NAME: &str = "history.sqlite3";

/// Lo que devolvió un proveedor para una entrada.
#[derive(Clone, PartialEq, Eq)]
pub enum HistoryOutcome {
    Translation(String),
    /// Mensaje de error ya mostrable; se guarda para recordar qué servicio falló.
    Failed(String),
}

#[derive(Clone, PartialEq, Eq)]
pub struct HistoryResult {
    /// Id kebab-case del proveedor (`deepl`).
    pub provider_id: String,
    pub outcome: HistoryOutcome,
}

/// Una entrada por guardar. El id y la fecha los pone `History::add`.
#[derive(Clone, PartialEq, Eq)]
pub struct NewHistoryEntry {
    pub source_text: String,
    /// `None` si no se conoce el idioma de origen.
    pub source_lang: Option<Lang>,
    pub target_lang: Lang,
    /// En el orden en que se muestran los proveedores.
    pub results: Vec<HistoryResult>,
    pub is_favorite: bool,
}

/// Una entrada guardada.
#[derive(Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub id: i64,
    /// Milisegundos desde 1970-01-01 UTC.
    pub created_at: i64,
    pub source_text: String,
    pub source_lang: Option<Lang>,
    pub target_lang: Lang,
    pub results: Vec<HistoryResult>,
    pub is_favorite: bool,
}

impl fmt::Debug for HistoryOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Translation(text) => write!(f, "Translation(<{} bytes>)", text.len()),
            Self::Failed(_) => f.write_str("Failed(<oculto>)"),
        }
    }
}

impl fmt::Debug for HistoryResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HistoryResult")
            .field("provider_id", &self.provider_id)
            .field("outcome", &self.outcome)
            .finish()
    }
}

impl fmt::Debug for NewHistoryEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NewHistoryEntry")
            .field(
                "source_text",
                &format_args!("<{} bytes>", self.source_text.len()),
            )
            .field("source_lang", &self.source_lang)
            .field("target_lang", &self.target_lang)
            .field("results", &self.results)
            .field("is_favorite", &self.is_favorite)
            .finish()
    }
}

impl fmt::Debug for HistoryEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HistoryEntry")
            .field("id", &self.id)
            .field("created_at", &self.created_at)
            .field(
                "source_text",
                &format_args!("<{} bytes>", self.source_text.len()),
            )
            .field("source_lang", &self.source_lang)
            .field("target_lang", &self.target_lang)
            .field("results", &self.results)
            .field("is_favorite", &self.is_favorite)
            .finish()
    }
}

/// Qué entradas listar.
enum Filter {
    All,
    Favorites,
    /// Patrón de `LIKE` ya escapado y en minúsculas (ver [`unicode_lower`]).
    Text(String),
}

pub struct History {
    connection: Mutex<Connection>,
    max_entries: usize,
}

impl fmt::Debug for History {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("History")
            .field("max_entries", &self.max_entries)
            .finish_non_exhaustive()
    }
}

/// `%APPDATA%\nawisimi\history.sqlite3`.
pub fn default_path() -> Result<PathBuf, StorageError> {
    Ok(app_dir()?.join(FILE_NAME))
}

impl History {
    /// Abre (o crea) la base y la migra a la última versión. Crea la carpeta si no existe.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        let path = path.as_ref();
        if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            fs::create_dir_all(dir).map_err(|error| StorageError::io(dir, error))?;
        }
        Self::from_connection(Connection::open(path)?)
    }

    /// Base en memoria, para pruebas.
    pub fn open_in_memory() -> Result<Self, StorageError> {
        Self::from_connection(Connection::open_in_memory()?)
    }

    fn from_connection(mut connection: Connection) -> Result<Self, StorageError> {
        // SQLite no aplica las claves foráneas (y con ellas el borrado en cascada) si no se pide.
        connection.pragma_update(None, "foreign_keys", true)?;
        // Si otro proceso tiene la base bloqueada (un respaldo, un antivirus), se espera un poco
        // antes de fallar.
        connection.busy_timeout(Duration::from_secs(5))?;
        // `lower` y `LIKE` de SQLite solo conocen mayúsculas ASCII; la búsqueda usa esta.
        connection.create_scalar_function(
            UNICODE_LOWER,
            1,
            FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
            |context| {
                Ok(context
                    .get::<Option<String>>(0)?
                    .map(|text| unicode_lower(&text)))
            },
        )?;
        migrations::migrate(&mut connection)?;
        Ok(Self {
            connection: Mutex::new(connection),
            max_entries: MAX_HISTORY_ENTRIES,
        })
    }

    /// Cambia el límite de entradas no favoritas (por defecto [`MAX_HISTORY_ENTRIES`]). Mínimo 1.
    #[must_use]
    pub fn with_max_entries(mut self, max: usize) -> Self {
        self.max_entries = max.max(1);
        self
    }

    // Un pánico en otro hilo no deja la base inservible: SQLite ya revirtió su transacción.
    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.connection
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Versión del esquema (`PRAGMA user_version`).
    pub fn schema_version(&self) -> Result<u32, StorageError> {
        migrations::current_version(&self.lock())
    }

    /// Guarda la entrada con la hora actual y devuelve su id. Si las no favoritas pasan del límite,
    /// borra las más viejas (nunca la recién guardada).
    pub fn add(&self, entry: &NewHistoryEntry) -> Result<i64, StorageError> {
        let mut connection = self.lock();
        let transaction = connection.transaction()?;
        transaction.execute(
            "INSERT INTO history_entries (created_at, source_text, source_lang, target_lang, is_favorite)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                now_millis(),
                entry.source_text,
                entry.source_lang.map(Lang::code),
                entry.target_lang.code(),
                entry.is_favorite,
            ],
        )?;
        let id = transaction.last_insert_rowid();
        {
            // Si un proveedor viene repetido, gana el último valor pero conserva su primer lugar
            // (`INSERT OR REPLACE` borraría la fila y la movería al final).
            let mut insert = transaction.prepare_cached(
                "INSERT INTO history_results (entry_id, provider_id, text, error)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (entry_id, provider_id)
                 DO UPDATE SET text = excluded.text, error = excluded.error",
            )?;
            for result in &entry.results {
                let (text, error) = match &result.outcome {
                    HistoryOutcome::Translation(text) => (Some(text), None),
                    HistoryOutcome::Failed(error) => (None, Some(error)),
                };
                insert.execute(params![id, result.provider_id, text, error])?;
            }
        }
        trim(&transaction, self.max_entries, Some(id))?;
        transaction.commit()?;
        Ok(id)
    }

    /// Las `limit` entradas más recientes, de la más nueva a la más vieja.
    pub fn recent(&self, limit: usize) -> Result<Vec<HistoryEntry>, StorageError> {
        self.list(&Filter::All, limit)
    }

    /// Las favoritas, de la más nueva a la más vieja.
    pub fn favorites(&self, limit: usize) -> Result<Vec<HistoryEntry>, StorageError> {
        self.list(&Filter::Favorites, limit)
    }

    /// Entradas cuyo texto original o alguna traducción contiene `text`, de la más nueva a la más
    /// vieja. Un texto en blanco equivale a [`History::recent`].
    ///
    /// No distingue mayúsculas de minúsculas en ningún alfabeto («á» encuentra «Á», «привет»
    /// encuentra «ПРИВЕТ»). La comparación es por carácter, sin normalizar: «é» escrita como una
    /// sola letra no coincide con «e» más un acento combinado.
    pub fn search(&self, text: &str, limit: usize) -> Result<Vec<HistoryEntry>, StorageError> {
        let text = text.trim();
        if text.is_empty() {
            return self.recent(limit);
        }
        self.list(&Filter::Text(like_pattern(&unicode_lower(text))), limit)
    }

    /// Marca o desmarca una entrada como favorita. Devuelve `false` si el id no existe.
    pub fn set_favorite(&self, id: i64, favorite: bool) -> Result<bool, StorageError> {
        let mut connection = self.lock();
        let transaction = connection.transaction()?;
        let changed = transaction.execute(
            "UPDATE history_entries SET is_favorite = ?2 WHERE id = ?1",
            params![id, favorite],
        )?;
        if changed > 0 && !favorite {
            // Una entrada que deja de ser favorita vuelve a poder borrarse por el límite.
            trim(&transaction, self.max_entries, None)?;
        }
        transaction.commit()?;
        Ok(changed > 0)
    }

    /// Borra una entrada y sus resultados. Devuelve `false` si el id no existe.
    pub fn delete(&self, id: i64) -> Result<bool, StorageError> {
        let changed = self
            .lock()
            .execute("DELETE FROM history_entries WHERE id = ?1", [id])?;
        Ok(changed > 0)
    }

    /// Vacía el historial y devuelve cuántas entradas borró. Con `keep_favorites` conserva las
    /// favoritas.
    pub fn clear(&self, keep_favorites: bool) -> Result<usize, StorageError> {
        let sql = if keep_favorites {
            "DELETE FROM history_entries WHERE is_favorite = 0"
        } else {
            "DELETE FROM history_entries"
        };
        Ok(self.lock().execute(sql, [])?)
    }

    fn list(&self, filter: &Filter, limit: usize) -> Result<Vec<HistoryEntry>, StorageError> {
        let connection = self.lock();
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let mut entries = match filter {
            Filter::All => connection
                .prepare_cached(&select_sql("", "?1"))?
                .query_map(params![limit], read_entry)?
                .collect::<Result<Vec<_>, _>>()?,
            Filter::Favorites => connection
                .prepare_cached(&select_sql("WHERE is_favorite = 1", "?1"))?
                .query_map(params![limit], read_entry)?
                .collect::<Result<Vec<_>, _>>()?,
            Filter::Text(pattern) => connection
                .prepare_cached(&select_sql(
                    "WHERE unicode_lower(source_text) LIKE ?1 ESCAPE '\\'
                     OR EXISTS (SELECT 1 FROM history_results r
                                WHERE r.entry_id = history_entries.id
                                  AND unicode_lower(r.text) LIKE ?1 ESCAPE '\\')",
                    "?2",
                ))?
                .query_map(params![pattern, limit], read_entry)?
                .collect::<Result<Vec<_>, _>>()?,
        };

        let mut results = connection.prepare_cached(
            "SELECT provider_id, text, error FROM history_results WHERE entry_id = ?1 ORDER BY rowid",
        )?;
        for entry in &mut entries {
            entry.results = results
                .query_map([entry.id], |row| {
                    let text: Option<String> = row.get(1)?;
                    let error: Option<String> = row.get(2)?;
                    Ok(HistoryResult {
                        provider_id: row.get(0)?,
                        // El `CHECK` de la tabla garantiza que hay uno de los dos.
                        outcome: match text {
                            Some(text) => HistoryOutcome::Translation(text),
                            None => HistoryOutcome::Failed(error.unwrap_or_default()),
                        },
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
        }
        Ok(entries)
    }
}

fn select_sql(filter: &str, limit_param: &str) -> String {
    // El id crece con cada inserción: ordenar por él equivale a ordenar por fecha y no depende de
    // que el reloj del sistema no se mueva.
    format!(
        "SELECT id, created_at, source_text, source_lang, target_lang, is_favorite
         FROM history_entries {filter} ORDER BY id DESC LIMIT {limit_param}"
    )
}

fn read_entry(row: &Row<'_>) -> rusqlite::Result<HistoryEntry> {
    let source_lang: Option<String> = row.get(3)?;
    let target_lang: String = row.get(4)?;
    Ok(HistoryEntry {
        id: row.get(0)?,
        created_at: row.get(1)?,
        source_text: row.get(2)?,
        // Un código que esta versión no conoce (base escrita por una versión futura) no debe
        // tumbar todo el listado: el origen queda sin idioma y el destino cae en inglés.
        source_lang: source_lang.and_then(|code| Lang::from_code(&code)),
        target_lang: Lang::from_code(&target_lang).unwrap_or(Lang::English),
        results: Vec::new(),
        is_favorite: row.get(5)?,
    })
}

/// Borra las entradas no favoritas más viejas que sobren sobre `max`, sin tocar `keep`. Las
/// favoritas no cuentan: pueden ser tantas como el usuario quiera.
fn trim(transaction: &Transaction<'_>, max: usize, keep: Option<i64>) -> rusqlite::Result<usize> {
    let total: i64 = transaction.query_row(
        "SELECT COUNT(*) FROM history_entries WHERE is_favorite = 0",
        [],
        |row| row.get(0),
    )?;
    let excess = total - i64::try_from(max).unwrap_or(i64::MAX);
    if excess <= 0 {
        return Ok(0);
    }
    transaction.execute(
        "DELETE FROM history_entries WHERE id IN (
             SELECT id FROM history_entries
             WHERE is_favorite = 0 AND id IS NOT ?2
             ORDER BY id ASC LIMIT ?1)",
        params![excess, keep],
    )
}

/// Nombre de la función SQL que pasa a minúsculas con reglas Unicode.
const UNICODE_LOWER: &str = "unicode_lower";

/// Minúsculas por carácter. No se usa `str::to_lowercase` porque este mira el contexto (la sigma
/// final «ς»): el patrón y el texto, al ser cadenas distintas, darían letras distintas.
fn unicode_lower(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).collect()
}

/// `%texto%` con `\`, `%` y `_` escapados, para buscar el texto tal cual.
fn like_pattern(text: &str) -> String {
    let mut pattern = String::with_capacity(text.len() + 2);
    pattern.push('%');
    for c in text.chars() {
        if matches!(c, '\\' | '%' | '_') {
            pattern.push('\\');
        }
        pattern.push(c);
    }
    pattern.push('%');
    pattern
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn entry(text: &str) -> NewHistoryEntry {
        NewHistoryEntry {
            source_text: text.to_owned(),
            source_lang: Some(Lang::English),
            target_lang: Lang::Spanish,
            results: vec![
                HistoryResult {
                    provider_id: "deepl".into(),
                    outcome: HistoryOutcome::Translation(format!("traducción de {text}")),
                },
                HistoryResult {
                    provider_id: "openai-compat".into(),
                    outcome: HistoryOutcome::Failed("error de red".into()),
                },
            ],
            is_favorite: false,
        }
    }

    fn texts(entries: &[HistoryEntry]) -> Vec<&str> {
        entries.iter().map(|e| e.source_text.as_str()).collect()
    }

    fn count(history: &History, table: &str) -> i64 {
        history
            .lock()
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap()
    }

    #[test]
    fn a_new_database_is_migrated_and_empty() {
        let history = History::open_in_memory().unwrap();
        assert_eq!(
            history.schema_version().unwrap(),
            migrations::latest_version()
        );
        assert!(history.recent(10).unwrap().is_empty());
    }

    #[test]
    fn add_and_read_back() {
        let history = History::open_in_memory().unwrap();
        let new = NewHistoryEntry {
            source_lang: None,
            ..entry("hello")
        };
        let id = history.add(&new).unwrap();
        let saved = history.recent(10).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].id, id);
        assert_eq!(saved[0].source_text, "hello");
        assert_eq!(saved[0].source_lang, None);
        assert_eq!(saved[0].target_lang, Lang::Spanish);
        assert!(!saved[0].is_favorite);
        assert!(saved[0].created_at > 1_700_000_000_000);
        // Los resultados conservan el orden y distinguen texto de error.
        assert_eq!(saved[0].results, new.results);
    }

    #[test]
    fn recent_is_newest_first_and_respects_the_limit() {
        let history = History::open_in_memory().unwrap();
        for text in ["uno", "dos", "tres"] {
            history.add(&entry(text)).unwrap();
        }
        assert_eq!(texts(&history.recent(10).unwrap()), ["tres", "dos", "uno"]);
        assert_eq!(texts(&history.recent(2).unwrap()), ["tres", "dos"]);
        assert!(history.recent(0).unwrap().is_empty());
    }

    #[test]
    fn the_limit_drops_the_oldest_non_favorites() {
        let history = History::open_in_memory().unwrap().with_max_entries(3);
        let first = history.add(&entry("uno")).unwrap();
        history.add(&entry("dos")).unwrap();
        history.add(&entry("tres")).unwrap();
        assert!(history.set_favorite(first, true).unwrap());
        history.add(&entry("cuatro")).unwrap();
        history.add(&entry("cinco")).unwrap();
        // «uno» es favorita y no cuenta: quedan 3 no favoritas y se fue solo «dos».
        assert_eq!(
            texts(&history.recent(10).unwrap()),
            ["cinco", "cuatro", "tres", "uno"]
        );
        // Sus resultados se borran con ellas.
        assert_eq!(count(&history, "history_results"), 8);
    }

    #[test]
    fn favorites_do_not_count_against_the_limit() {
        let history = History::open_in_memory().unwrap().with_max_entries(2);
        // Muchas favoritas no desplazan a las demás entradas.
        for text in ["f1", "f2", "f3", "f4"] {
            history
                .add(&NewHistoryEntry {
                    is_favorite: true,
                    ..entry(text)
                })
                .unwrap();
        }
        for text in ["a", "b", "c"] {
            history.add(&entry(text)).unwrap();
        }
        assert_eq!(
            texts(&history.recent(10).unwrap()),
            ["c", "b", "f4", "f3", "f2", "f1"]
        );
        // Al quitar una favorita, vuelve a contar y se borra la más vieja de las no favoritas.
        let f1 = history.recent(10).unwrap()[5].id;
        assert!(history.set_favorite(f1, false).unwrap());
        assert_eq!(
            texts(&history.recent(10).unwrap()),
            ["c", "b", "f4", "f3", "f2"]
        );
    }

    #[test]
    fn a_new_entry_survives_even_with_a_limit_of_one() {
        let history = History::open_in_memory().unwrap().with_max_entries(1);
        history.add(&entry("a")).unwrap();
        history.add(&entry("b")).unwrap();
        assert_eq!(texts(&history.recent(10).unwrap()), ["b"]);
    }

    #[test]
    fn default_limit_is_applied() {
        let history = History::open_in_memory().unwrap();
        let blank = NewHistoryEntry {
            results: Vec::new(),
            ..entry("x")
        };
        for _ in 0..MAX_HISTORY_ENTRIES + 5 {
            history.add(&blank).unwrap();
        }
        assert_eq!(
            count(&history, "history_entries"),
            MAX_HISTORY_ENTRIES as i64
        );
    }

    #[test]
    fn search_matches_source_and_translations() {
        let history = History::open_in_memory().unwrap();
        history.add(&entry("Good morning")).unwrap();
        history.add(&entry("See you later")).unwrap();
        history
            .add(&NewHistoryEntry {
                results: vec![HistoryResult {
                    provider_id: "deepl".into(),
                    outcome: HistoryOutcome::Translation("buenas noches".into()),
                }],
                ..entry("Good night")
            })
            .unwrap();

        // Sin distinguir mayúsculas y en el original.
        assert_eq!(
            texts(&history.search("MORNING", 10).unwrap()),
            ["Good morning"]
        );
        // En la traducción.
        assert_eq!(
            texts(&history.search("noches", 10).unwrap()),
            ["Good night"]
        );
        // «traducción de ...» solo está en las que tienen ese texto de resultado.
        assert_eq!(history.search("traducción", 10).unwrap().len(), 2);
        assert_eq!(texts(&history.search("good", 1).unwrap()), ["Good night"]);
        assert!(history.search("zzz", 10).unwrap().is_empty());
        // En blanco: lo más reciente.
        assert_eq!(history.search("   ", 10).unwrap().len(), 3);
    }

    #[test]
    fn search_ignores_case_in_every_alphabet() {
        let history = History::open_in_memory().unwrap();
        history.add(&entry("ПРИВЕТ, мир")).unwrap();
        history.add(&entry("ÁRBOL grande")).unwrap();
        history.add(&entry("camión Ñandú")).unwrap();
        history
            .add(&NewHistoryEntry {
                results: vec![HistoryResult {
                    provider_id: "deepl".into(),
                    outcome: HistoryOutcome::Translation("ÉXITO total".into()),
                }],
                ..entry("success")
            })
            .unwrap();

        // Mayúsculas guardadas, búsqueda en minúsculas.
        assert_eq!(
            texts(&history.search("привет", 10).unwrap()),
            ["ПРИВЕТ, мир"]
        );
        assert_eq!(
            texts(&history.search("árbol", 10).unwrap()),
            ["ÁRBOL grande"]
        );
        assert_eq!(
            texts(&history.search("ñandú", 10).unwrap()),
            ["camión Ñandú"]
        );
        // Y al revés: minúsculas guardadas, búsqueda en mayúsculas.
        assert_eq!(
            texts(&history.search("CAMIÓN", 10).unwrap()),
            ["camión Ñandú"]
        );
        assert_eq!(texts(&history.search("МИР", 10).unwrap()), ["ПРИВЕТ, мир"]);
        // En la traducción.
        assert_eq!(texts(&history.search("éxito", 10).unwrap()), ["success"]);
        // Una letra distinta no coincide.
        assert!(history.search("arbol", 10).unwrap().is_empty());
    }

    #[test]
    fn unicode_lower_works_per_character() {
        assert_eq!(unicode_lower("ÁÉÍ ПРИВЕТ Straße"), "áéí привет straße");
        // La sigma final no cambia según el contexto: patrón y texto coinciden siempre.
        assert_eq!(unicode_lower("ΑΣ"), "ασ");
    }

    #[test]
    fn search_treats_wildcards_literally() {
        let history = History::open_in_memory().unwrap();
        history.add(&entry("100% real")).unwrap();
        history.add(&entry("snake_case")).unwrap();
        history.add(&entry("otra cosa")).unwrap();
        assert_eq!(texts(&history.search("%", 10).unwrap()), ["100% real"]);
        assert_eq!(texts(&history.search("e_c", 10).unwrap()), ["snake_case"]);
        assert!(history.search("\\", 10).unwrap().is_empty());
    }

    #[test]
    fn favorites_can_be_toggled_and_listed() {
        let history = History::open_in_memory().unwrap();
        let a = history.add(&entry("a")).unwrap();
        history.add(&entry("b")).unwrap();
        assert!(history.set_favorite(a, true).unwrap());
        assert_eq!(texts(&history.favorites(10).unwrap()), ["a"]);
        assert!(
            history
                .recent(10)
                .unwrap()
                .iter()
                .any(|e| e.id == a && e.is_favorite)
        );
        assert!(history.set_favorite(a, false).unwrap());
        assert!(history.favorites(10).unwrap().is_empty());
        assert!(!history.set_favorite(9999, true).unwrap());
    }

    #[test]
    fn delete_removes_the_entry_and_its_results() {
        let history = History::open_in_memory().unwrap();
        let a = history.add(&entry("a")).unwrap();
        history.add(&entry("b")).unwrap();
        assert!(history.delete(a).unwrap());
        assert!(!history.delete(a).unwrap());
        assert_eq!(texts(&history.recent(10).unwrap()), ["b"]);
        assert_eq!(count(&history, "history_results"), 2);
    }

    #[test]
    fn clear_can_keep_favorites() {
        let history = History::open_in_memory().unwrap();
        let a = history.add(&entry("a")).unwrap();
        history.add(&entry("b")).unwrap();
        history.set_favorite(a, true).unwrap();
        assert_eq!(history.clear(true).unwrap(), 1);
        assert_eq!(texts(&history.recent(10).unwrap()), ["a"]);
        assert_eq!(history.clear(false).unwrap(), 1);
        assert!(history.recent(10).unwrap().is_empty());
        assert_eq!(count(&history, "history_results"), 0);
    }

    #[test]
    fn duplicated_providers_keep_the_last_result() {
        let history = History::open_in_memory().unwrap();
        let mut new = entry("x");
        new.results.push(HistoryResult {
            provider_id: "deepl".into(),
            outcome: HistoryOutcome::Translation("segunda".into()),
        });
        history.add(&new).unwrap();
        let saved = history.recent(1).unwrap();
        let deepl: Vec<_> = saved[0]
            .results
            .iter()
            .filter(|r| r.provider_id == "deepl")
            .collect();
        assert_eq!(deepl.len(), 1);
        assert_eq!(
            deepl[0].outcome,
            HistoryOutcome::Translation("segunda".into())
        );
        // Conserva su primer lugar: no se reordena.
        let order: Vec<&str> = saved[0]
            .results
            .iter()
            .map(|r| r.provider_id.as_str())
            .collect();
        assert_eq!(order, ["deepl", "openai-compat"]);
    }

    #[test]
    fn a_repeated_provider_can_turn_a_failure_into_a_translation() {
        let history = History::open_in_memory().unwrap();
        let new = NewHistoryEntry {
            results: vec![
                HistoryResult {
                    provider_id: "deepl".into(),
                    outcome: HistoryOutcome::Failed("fallo".into()),
                },
                HistoryResult {
                    provider_id: "deepl".into(),
                    outcome: HistoryOutcome::Translation("ok".into()),
                },
            ],
            ..entry("x")
        };
        history.add(&new).unwrap();
        let saved = history.recent(1).unwrap();
        assert_eq!(
            saved[0].results,
            [HistoryResult {
                provider_id: "deepl".into(),
                outcome: HistoryOutcome::Translation("ok".into()),
            }]
        );
    }

    #[test]
    fn ids_are_never_reused_after_deleting_the_newest_entry() {
        let history = History::open_in_memory().unwrap();
        history.add(&entry("a")).unwrap();
        let last = history.add(&entry("b")).unwrap();
        assert!(history.delete(last).unwrap());
        let next = history.add(&entry("c")).unwrap();
        assert!(next > last, "{next} <= {last}");
        // `clear` tampoco reinicia la secuencia.
        history.clear(false).unwrap();
        assert!(history.add(&entry("d")).unwrap() > next);
    }

    /// Varias aperturas simultáneas de una base nueva no deben fallar con `database is locked`.
    #[test]
    fn concurrent_opens_of_a_new_file_all_succeed() {
        const THREADS: usize = 8;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.sqlite3");
        let barrier = std::sync::Barrier::new(THREADS);
        let results: Vec<Result<u32, StorageError>> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..THREADS)
                .map(|_| {
                    scope.spawn(|| {
                        barrier.wait();
                        History::open(&path).and_then(|history| history.schema_version())
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        for result in results {
            assert_eq!(result.unwrap(), migrations::latest_version());
        }
    }

    #[test]
    fn data_survives_reopening_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("datos").join("history.sqlite3");
        {
            let history = History::open(&path).unwrap();
            history.add(&entry("persistente")).unwrap();
        }
        let history = History::open(&path).unwrap();
        assert_eq!(texts(&history.recent(10).unwrap()), ["persistente"]);
        assert_eq!(
            history.schema_version().unwrap(),
            migrations::latest_version()
        );
    }

    #[test]
    fn refuses_a_file_from_a_newer_version() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.sqlite3");
        {
            let connection = Connection::open(&path).unwrap();
            connection
                .pragma_update(None, "user_version", migrations::latest_version() + 1)
                .unwrap();
        }
        assert!(matches!(
            History::open(&path),
            Err(StorageError::DatabaseTooNew { .. })
        ));
    }

    #[test]
    fn unknown_language_codes_do_not_break_the_listing() {
        let history = History::open_in_memory().unwrap();
        history.add(&entry("a")).unwrap();
        history
            .lock()
            .execute(
                "UPDATE history_entries SET source_lang = 'xx', target_lang = 'yy'",
                [],
            )
            .unwrap();
        let saved = history.recent(10).unwrap();
        assert_eq!(saved[0].source_lang, None);
        assert_eq!(saved[0].target_lang, Lang::English);
    }

    #[test]
    fn debug_hides_the_texts() {
        let history = History::open_in_memory().unwrap();
        let new = entry("texto-privado");
        history.add(&new).unwrap();
        let shown = format!("{new:?} {:?}", history.recent(1).unwrap());
        assert!(!shown.contains("texto-privado"), "{shown}");
        assert!(!shown.contains("error de red"), "{shown}");
    }

    #[test]
    fn history_can_be_shared_between_threads() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<History>();
    }

    #[test]
    fn default_path_ends_with_nawisimi_history() {
        if let Ok(path) = default_path() {
            assert!(path.ends_with(Path::new("nawisimi").join("history.sqlite3")));
        }
    }
}
