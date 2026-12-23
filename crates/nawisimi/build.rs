use slint_build::{CompilerConfiguration, DefaultTranslationContext};

fn main() {
    // Las traducciones van dentro del ejecutable: `lang/<idioma>/LC_MESSAGES/nawisimi.po` (el nombre del
    // archivo es el del crate). Sin contexto por defecto, una frase repetida en varias ventanas se
    // traduce una sola vez (decisión 0008).
    let config = CompilerConfiguration::new()
        .with_style("fluent".into())
        .with_bundled_translations("lang")
        .with_default_translation_context(DefaultTranslationContext::None);
    slint_build::compile_with_config("ui/app.slint", config)
        .expect("no se pudo compilar la interfaz de Slint");
    // Recompilar al cambiar un .po o al agregar un idioma. slint-build ya lo avisa; aquí queda
    // explícito para que no dependa de ese detalle.
    println!("cargo:rerun-if-changed=lang");

    embed_windows_icon();
}

/// Incrusta `assets/nawisimi.ico` como recurso del .exe: es el ícono del Explorador, de la barra de
/// tareas y del acceso directo que crea Velopack. Winresource también copia la versión y el nombre de
/// `Cargo.toml` a las propiedades del archivo.
fn embed_windows_icon() {
    // `#[cfg(windows)]` miraría el sistema que compila el build script, no el destino; por eso se lee
    // la variable de Cargo en tiempo de ejecución.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    println!("cargo:rerun-if-changed=assets/nawisimi.ico");
    let mut resource = winresource::WindowsResource::new();
    resource.set_icon("assets/nawisimi.ico");
    resource
        .compile()
        .expect("no se pudo incrustar el ícono en el ejecutable");
}
