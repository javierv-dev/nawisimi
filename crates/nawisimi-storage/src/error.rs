use std::io;
use std::path::{Path, PathBuf};

use thiserror::Error;

/// Error del almacenamiento. Los mensajes nunca incluyen valores de API keys ni texto del usuario,
/// y su `Debug` tampoco.
#[derive(Debug, Error)]
pub enum StorageError {
    #[error("no se pudo acceder a «{}»: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    /// Sin el texto del archivo: `toml::de::Error` lo repite en su `Display` (la línea que falla)
    /// y en su `Debug` (el archivo entero), y una API key pegada a mano terminaría en los logs.
    #[error(
        "el archivo de configuración no es TOML válido (línea {line}, columna {column}): {message}"
    )]
    TomlParse {
        line: usize,
        column: usize,
        message: String,
    },
    #[error("no se pudo escribir la configuración como TOML: {0}")]
    TomlWrite(#[from] toml::ser::Error),
    #[error("error de la base de datos del historial: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// Descripción ya depurada: `keyring::Error` lleva los bytes del secreto en algunas variantes
    /// (`BadEncoding`, `BadDataFormat`) y su `Debug` los imprimiría. Ver `From<keyring::Error>`.
    #[error("error del Administrador de credenciales: {0}")]
    Keyring(String),
    /// Windows no devolvió la carpeta de datos del usuario (`%APPDATA%`).
    #[error("no se encontró la carpeta de datos del usuario")]
    NoAppDirectory,
    /// La base la creó una versión más nueva de la app. Abrirla podría dañar sus datos.
    #[error(
        "el historial tiene la versión {found} y esta versión de Nawisimi solo entiende hasta la {supported}"
    )]
    DatabaseTooNew { found: u32, supported: u32 },
    /// Un valor no tiene la forma que pide el esquema (por ejemplo, un secreto que no es texto).
    #[error("valor inválido para «{key}»: {reason}")]
    InvalidValue { key: String, reason: &'static str },
}

impl StorageError {
    pub(crate) fn io(path: &Path, source: io::Error) -> Self {
        Self::Io {
            path: path.to_owned(),
            source,
        }
    }

    /// Convierte el error del parser sin conservar el texto de entrada. Solo se usan el mensaje y
    /// la posición, y el mensaje de `toml` describe el problema (`expected newline`, `invalid
    /// string`) sin repetir el valor.
    pub(crate) fn toml_parse(text: &str, error: &toml::de::Error) -> Self {
        // Sin posición (no ocurre con errores de sintaxis) se señala el inicio del archivo.
        let offset = error.span().map_or(0, |span| span.start.min(text.len()));
        let before = text.get(..offset).unwrap_or_default();
        let line = before.matches('\n').count() + 1;
        let column = before
            .rsplit('\n')
            .next()
            .map_or(0, |last| last.chars().count())
            + 1;
        Self::TomlParse {
            line,
            column,
            message: error.message().to_owned(),
        }
    }
}

impl From<keyring::Error> for StorageError {
    fn from(error: keyring::Error) -> Self {
        use keyring::Error as K;
        // Se describe cada variante a mano: nunca se usa el `Display` ni el `Debug` de las que
        // cargan los bytes del secreto. Los errores de la plataforma sí se muestran (vienen del
        // sistema operativo y no incluyen el secreto).
        let description = match &error {
            K::PlatformFailure(platform) => format!("falló el almacén del sistema: {platform}"),
            K::NoStorageAccess(platform) => format!("no se pudo acceder al almacén: {platform}"),
            K::NoEntry => "no existe la credencial".to_owned(),
            K::BadEncoding(_) => "el secreto guardado no es texto UTF-8".to_owned(),
            K::BadDataFormat(_, platform) => {
                format!("el secreto guardado tiene un formato inválido: {platform}")
            }
            K::BadStoreFormat(_) => "el almacén tiene un formato inválido".to_owned(),
            K::TooLong(name, limit) => format!("«{name}» supera el límite de {limit} caracteres"),
            K::Invalid(name, _) => format!("el atributo «{name}» no es válido"),
            K::Ambiguous(entries) => format!("{} credenciales coinciden", entries.len()),
            K::NoDefaultStore => "no hay un almacén de credenciales configurado".to_owned(),
            K::NotSupportedByStore(_) => "el almacén no admite la operación".to_owned(),
            // `keyring::Error` es `non_exhaustive`: una variante futura cae aquí sin datos.
            _ => "error desconocido".to_owned(),
        };
        Self::Keyring(description)
    }
}
