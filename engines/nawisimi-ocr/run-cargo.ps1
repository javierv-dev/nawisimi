# Ejecuta cargo para el motor PaddleOCR (nawisimi-ocr) con la CRT dinámica.
#
#   .\engines\nawisimi-ocr\run-cargo.ps1 build --release
#   .\engines\nawisimi-ocr\run-cargo.ps1 clippy --all-targets '--' -D warnings
#   .\engines\nawisimi-ocr\run-cargo.ps1 test
#
# El `--` que separa las opciones de cargo de las de clippy va entre comillas: PowerShell se come el
# `--` sin ellas.
#
# Por qué existe: el `.cargo/config.toml` de la raíz fija `crt-static` para nawisimi (decisión 0009),
# pero los binarios de ONNX Runtime usan la CRT dinámica. Una configuración de Cargo no puede
# deshacer esa bandera (las `rustflags` se suman), y la variable `RUSTFLAGS` sí las reemplaza.
# Cargo se ejecuta desde esta carpeta para que valga su propio `.cargo/config.toml`, que manda la
# salida a `target\ocr-engine` del repositorio. Decisión 0011.
# `RUSTFLAGS` se fija solo mientras corre cargo y se devuelve a como estaba: el script se ejecuta en la
# sesión del que lo llama, y si la variable se quedara puesta, el siguiente `cargo build` de nawisimi en
# esa misma sesión saldría con CRT dinámica en vez de `crt-static`.
$previousFlags = $env:RUSTFLAGS
$env:RUSTFLAGS = '-C target-feature=-crt-static'
Push-Location $PSScriptRoot
try {
    & cargo @args
    $code = $LASTEXITCODE
}
finally {
    Pop-Location
    $env:RUSTFLAGS = $previousFlags
}
exit $code
