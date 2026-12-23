//! Falla pronto si se compila con `crt-static`: los binarios de ONNX Runtime usan la CRT dinámica y
//! enlazar las dos da decenas de errores `LNK2038` difíciles de entender.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let features = std::env::var("CARGO_CFG_TARGET_FEATURE").unwrap_or_default();
    assert!(
        !features.split(',').any(|feature| feature == "crt-static"),
        "nawisimi-ocr se compila con la CRT dinámica, y el .cargo/config.toml de la raíz activa \
         crt-static. Usa engines/nawisimi-ocr/run-cargo.ps1 (por ejemplo: \
         .\\engines\\nawisimi-ocr\\run-cargo.ps1 build --release). Ver docs/decisiones/0011-motor-paddleocr.md."
    );
}
