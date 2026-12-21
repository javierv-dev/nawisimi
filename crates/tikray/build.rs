use slint_build::{CompilerConfiguration, DefaultTranslationContext};

fn main() {
    // Las traducciones van dentro del ejecutable: `lang/<idioma>/LC_MESSAGES/tikray.po` (el nombre del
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
}
