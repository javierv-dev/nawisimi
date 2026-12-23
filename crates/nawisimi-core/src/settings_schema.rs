//! Configuración declarada como datos: cada proveedor describe sus campos y la interfaz arma el
//! formulario. Ningún proveedor dibuja su propia ventana.

use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SettingsSchema {
    pub fields: Vec<SettingsField>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SettingsField {
    /// Clave estable en el `config.toml` y en el Administrador de credenciales: `api_key`.
    pub key: &'static str,
    /// Etiqueta en inglés; la interfaz la traduce.
    pub label: &'static str,
    pub kind: FieldKind,
    pub required: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum FieldKind {
    Text {
        default: Option<String>,
    },
    /// Se guarda en el Administrador de credenciales, nunca en el TOML.
    Secret,
    Url {
        default: Option<String>,
    },
    Select {
        options: Vec<String>,
        default: usize,
    },
    Number {
        min: f64,
        max: f64,
        default: f64,
    },
    Toggle {
        default: bool,
    },
    /// Texto de varias líneas que el formulario muestra ya escrito con `default`, para que el
    /// usuario lo edite (por ejemplo, un prompt). Igual que los demás defectos, no se guarda: si
    /// una versión nueva mejora la plantilla, la recibe quien no la cambió.
    Template {
        default: String,
    },
    /// Objeto JSON de varias líneas, opcional. El formulario valida que sea un objeto antes de
    /// guardarlo. `placeholder` es el texto gris del campo vacío: ejemplos para copiar.
    Json {
        placeholder: String,
    },
}

impl FieldKind {
    /// Valor que toma el campo si el usuario no lo cambió.
    pub fn default_value(&self) -> Option<SettingValue> {
        match self {
            Self::Text { default } | Self::Url { default } => {
                default.clone().map(SettingValue::Text)
            }
            Self::Template { default } => Some(SettingValue::Text(default.clone())),
            Self::Secret | Self::Json { .. } => None,
            Self::Select { options, default } => {
                options.get(*default).cloned().map(SettingValue::Text)
            }
            Self::Number { default, .. } => Some(SettingValue::Number(*default)),
            Self::Toggle { default } => Some(SettingValue::Toggle(*default)),
        }
    }
}

#[derive(Clone, PartialEq)]
pub enum SettingValue {
    /// Texto, URL, opción elegida o secreto.
    Text(String),
    Number(f64),
    Toggle(bool),
}

/// Sin `Debug` derivado: un valor puede ser una API key y no debe llegar a los logs.
impl std::fmt::Debug for SettingValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Text(_) => f.write_str("Text(<oculto>)"),
            Self::Number(value) => write!(f, "Number({value})"),
            Self::Toggle(value) => write!(f, "Toggle({value})"),
        }
    }
}

/// Pares clave y valor, prestados de un `SettingsValues`.
pub type Entries<'a> = Vec<(&'a str, &'a SettingValue)>;

/// Valores de un proveedor, ya juntados del `config.toml` y del Administrador de credenciales.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SettingsValues(BTreeMap<String, SettingValue>);

impl SettingsValues {
    /// Toma los valores por defecto del esquema y les aplica `values` encima. Un texto en blanco
    /// cuenta como "sin valor": si el usuario vacía la URL, vuelve la de por defecto.
    pub fn with_defaults(
        schema: &SettingsSchema,
        values: impl IntoIterator<Item = (String, SettingValue)>,
    ) -> Self {
        let mut map: BTreeMap<String, SettingValue> = schema
            .fields
            .iter()
            .filter_map(|field| Some((field.key.to_owned(), field.kind.default_value()?)))
            .collect();
        map.extend(values.into_iter().filter(
            |(_, value)| !matches!(value, SettingValue::Text(text) if text.trim().is_empty()),
        ));
        Self(map)
    }

    /// Todos los valores, para guardarlos.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &SettingValue)> {
        self.0.iter().map(|(key, value)| (key.as_str(), value))
    }

    /// Separa los valores que van al `config.toml` de los secretos, que van al Administrador de
    /// credenciales. Las claves que el esquema no conoce van con los primeros.
    pub fn split_secrets(&self, schema: &SettingsSchema) -> (Entries<'_>, Entries<'_>) {
        let is_secret = |key: &str| {
            schema
                .fields
                .iter()
                .any(|field| field.key == key && field.kind == FieldKind::Secret)
        };
        self.iter().partition(|(key, _)| !is_secret(key))
    }

    pub fn set(&mut self, key: impl Into<String>, value: SettingValue) {
        self.0.insert(key.into(), value);
    }

    pub fn get(&self, key: &str) -> Option<&SettingValue> {
        self.0.get(key)
    }

    /// Texto no vacío del campo, con los espacios de los bordes quitados.
    pub fn text(&self, key: &str) -> Option<&str> {
        match self.0.get(key) {
            Some(SettingValue::Text(text)) => Some(text.trim()).filter(|text| !text.is_empty()),
            _ => None,
        }
    }

    pub fn number(&self, key: &str) -> Option<f64> {
        match self.0.get(key) {
            Some(SettingValue::Number(value)) => Some(*value),
            _ => None,
        }
    }

    pub fn toggle(&self, key: &str) -> Option<bool> {
        match self.0.get(key) {
            Some(SettingValue::Toggle(value)) => Some(*value),
            _ => None,
        }
    }

    /// Campos obligatorios del esquema que no tienen valor.
    pub fn missing<'a>(&self, schema: &'a SettingsSchema) -> Vec<&'a str> {
        schema
            .fields
            .iter()
            .filter(|field| field.required && !self.has_value(field.key))
            .map(|field| field.key)
            .collect()
    }

    fn has_value(&self, key: &str) -> bool {
        match self.0.get(key) {
            Some(SettingValue::Text(text)) => !text.trim().is_empty(),
            Some(_) => true,
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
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
            ],
        }
    }

    #[test]
    fn defaults_are_applied_and_overridden() {
        let values = SettingsValues::with_defaults(
            &schema(),
            [(
                "base_url".to_owned(),
                SettingValue::Text("http://local".into()),
            )],
        );
        assert_eq!(values.text("base_url"), Some("http://local"));
        assert_eq!(values.number("temperature"), Some(0.3));
    }

    #[test]
    fn reports_missing_required_fields() {
        let mut values = SettingsValues::with_defaults(&schema(), []);
        assert_eq!(values.missing(&schema()), ["api_key"]);
        values.set("api_key", SettingValue::Text("  ".into()));
        assert_eq!(values.missing(&schema()), ["api_key"]);
        values.set("api_key", SettingValue::Text("k".into()));
        assert!(values.missing(&schema()).is_empty());
    }

    #[test]
    fn blank_text_falls_back_to_the_default() {
        let values = SettingsValues::with_defaults(
            &schema(),
            [("base_url".to_owned(), SettingValue::Text("  ".into()))],
        );
        assert_eq!(values.text("base_url"), Some("https://api.example.com"));
    }

    #[test]
    fn secrets_are_split_from_plain_values() {
        let mut values = SettingsValues::with_defaults(&schema(), []);
        values.set("api_key", SettingValue::Text("k".into()));
        let (plain, secrets) = values.split_secrets(&schema());
        let plain: Vec<&str> = plain.iter().map(|(key, _)| *key).collect();
        let secrets: Vec<&str> = secrets.iter().map(|(key, _)| *key).collect();
        assert_eq!(plain, ["base_url", "temperature"]);
        assert_eq!(secrets, ["api_key"]);
    }

    #[test]
    fn debug_hides_text_values() {
        let shown = format!("{:?}", SettingValue::Text("sk-secret".into()));
        assert!(!shown.contains("sk-secret"));
    }
}
