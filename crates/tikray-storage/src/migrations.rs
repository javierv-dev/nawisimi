//! Migraciones del historial. La versión del esquema vive en `PRAGMA user_version`: es un entero de
//! la cabecera del archivo, se lee sin consultar tablas y cambia dentro de la misma transacción
//! que el esquema, así que nunca queda desfasado.
//!
//! Para cambiar el esquema se agrega un paso AL FINAL de [`MIGRATIONS`]. Los pasos ya publicados no
//! se editan: las bases de los usuarios ya los aplicaron. (El paso 1 aún no se publica, por eso
//! todavía se puede ajustar.)

use rusqlite::{Connection, TransactionBehavior};

use crate::StorageError;

/// Paso 1 = versión 1, y así sucesivamente.
///
/// Los resultados por proveedor van en una tabla propia y no en una columna JSON: se pueden buscar
/// con SQL, un resultado es texto o error (lo garantiza el `CHECK`), se borran en cascada con su
/// entrada y no hace falta `serde_json`. El orden de los proveedores es el de inserción (`rowid`).
pub(crate) const MIGRATIONS: &[&str] = &["
    CREATE TABLE history_entries (
        -- AUTOINCREMENT: sin él, SQLite reutiliza el id de la última entrada borrada y `ORDER BY id`
        -- (que hace de orden por fecha) pondría una entrada nueva por debajo de otras más viejas.
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        created_at INTEGER NOT NULL,          -- milisegundos desde 1970-01-01 UTC
        source_text TEXT NOT NULL,
        source_lang TEXT,                     -- etiqueta BCP-47; NULL si no se conoce
        target_lang TEXT NOT NULL,
        is_favorite INTEGER NOT NULL DEFAULT 0 CHECK (is_favorite IN (0, 1))
    );
    CREATE INDEX idx_history_entries_favorite ON history_entries (is_favorite, id);

    CREATE TABLE history_results (
        entry_id INTEGER NOT NULL REFERENCES history_entries (id) ON DELETE CASCADE,
        provider_id TEXT NOT NULL,
        text TEXT,
        error TEXT,
        UNIQUE (entry_id, provider_id),
        CHECK ((text IS NULL) <> (error IS NULL))
    );
    "];

/// Versión a la que deja la base [`migrate`].
pub fn latest_version() -> u32 {
    version_of(MIGRATIONS)
}

fn version_of(steps: &[&str]) -> u32 {
    u32::try_from(steps.len()).unwrap_or(u32::MAX)
}

/// Lleva la base a la última versión.
pub fn migrate(connection: &mut Connection) -> Result<(), StorageError> {
    migrate_with(connection, MIGRATIONS)
}

pub(crate) fn current_version(connection: &Connection) -> Result<u32, StorageError> {
    Ok(connection.pragma_query_value(None, "user_version", |row| row.get(0))?)
}

/// Aplica en orden los pasos que faltan, cada uno en su transacción: si uno falla, la base queda
/// en la versión anterior a ese paso y no a medias.
///
/// Cada transacción es `IMMEDIATE`: toma el bloqueo de escritura al empezar y espera (según
/// `busy_timeout`) si otro la tiene. Con una transacción normal, dos aperturas simultáneas de una
/// base nueva leen la misma versión, las dos intentan escribir y SQLite hace fallar a una con
/// `SQLITE_BUSY` sin esperar. Ya con el bloqueo se vuelve a leer `user_version`: otro hilo o
/// proceso pudo aplicar el paso mientras se esperaba.
pub(crate) fn migrate_with(
    connection: &mut Connection,
    steps: &[&str],
) -> Result<(), StorageError> {
    let supported = version_of(steps);
    let found = current_version(connection)?;
    if found > supported {
        return Err(StorageError::DatabaseTooNew { found, supported });
    }
    for (index, sql) in steps.iter().enumerate().skip(found as usize) {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = current_version(&transaction)?;
        if current > supported {
            return Err(StorageError::DatabaseTooNew {
                found: current,
                supported,
            });
        }
        if current as usize > index {
            // Otro ya aplicó este paso; al soltar la transacción se revierte sin cambios.
            continue;
        }
        transaction.execute_batch(sql)?;
        // `user_version` no admite parámetros enlazados; el número es nuestro, no del usuario.
        transaction.pragma_update(None, "user_version", version_of(&steps[..=index]))?;
        transaction.commit()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn table_names(connection: &Connection) -> Vec<String> {
        let mut statement = connection
            // `sqlite_sequence` la crea AUTOINCREMENT; no es una tabla nuestra.
            .prepare(
                "SELECT name FROM sqlite_master
                 WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
            )
            .unwrap();
        statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    #[test]
    fn migrates_from_scratch_to_the_latest_version() {
        let mut connection = Connection::open_in_memory().unwrap();
        assert_eq!(current_version(&connection).unwrap(), 0);
        migrate(&mut connection).unwrap();
        assert_eq!(current_version(&connection).unwrap(), latest_version());
        assert_eq!(
            table_names(&connection),
            ["history_entries", "history_results"]
        );
    }

    #[test]
    fn running_twice_changes_nothing() {
        let mut connection = Connection::open_in_memory().unwrap();
        migrate(&mut connection).unwrap();
        connection
            .execute(
                "INSERT INTO history_entries (created_at, source_text, target_lang) VALUES (1, 'a', 'es')",
                [],
            )
            .unwrap();
        migrate(&mut connection).unwrap();
        let count: i64 = connection
            .query_row("SELECT COUNT(*) FROM history_entries", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn applies_only_the_missing_steps() {
        let steps = ["CREATE TABLE a (x)", "CREATE TABLE b (x)"];
        let mut connection = Connection::open_in_memory().unwrap();
        migrate_with(&mut connection, &steps[..1]).unwrap();
        assert_eq!(current_version(&connection).unwrap(), 1);
        migrate_with(&mut connection, &steps).unwrap();
        assert_eq!(current_version(&connection).unwrap(), 2);
        assert_eq!(table_names(&connection), ["a", "b"]);
    }

    #[test]
    fn a_failing_step_rolls_back_and_keeps_the_version() {
        let steps = [
            "CREATE TABLE a (x)",
            "CREATE TABLE b (x); SELECT * FROM no_existe;",
        ];
        let mut connection = Connection::open_in_memory().unwrap();
        assert!(migrate_with(&mut connection, &steps).is_err());
        assert_eq!(current_version(&connection).unwrap(), 1);
        assert_eq!(table_names(&connection), ["a"]);
    }

    #[test]
    fn refuses_a_database_from_a_newer_version() {
        let mut connection = Connection::open_in_memory().unwrap();
        connection
            .pragma_update(None, "user_version", latest_version() + 1)
            .unwrap();
        assert!(matches!(
            migrate(&mut connection),
            Err(StorageError::DatabaseTooNew { .. })
        ));
    }
}
