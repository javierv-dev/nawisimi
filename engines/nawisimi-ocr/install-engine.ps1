# Deja el motor PaddleOCR listo en una carpeta, junto a nawisimi.exe: `nawisimi-ocr.exe`, `models\` con los
# tres archivos, el aviso de licencias de terceros y las DLL de la CRT de Visual C++ (despliegue local,
# para que el motor funcione en un Windows sin ellas). Lo usan release.yml (carpeta `dist`) y el
# desarrollo local (README).
#
#   .\engines\nawisimi-ocr\run-cargo.ps1 build --release
#   .\engines\nawisimi-ocr\install-engine.ps1 -Destination target\release
#
# Los modelos se descargan del release v0.3.0 de GreatV/oar-ocr (Apache-2.0, conversiones a ONNX de
# PP-OCRv5 de PaddlePaddle) y se verifican con el SHA-256 de `models.sha256`: un archivo distinto no
# se instala. Con -ModelsFrom se copian de una carpeta (también verificados) en vez de descargarlos.
# No se copia DirectML.dll: el motor usa la del sistema. Decisión 0011.
param(
    # Carpeta de destino (se crea si no existe).
    [Parameter(Mandatory)][string]$Destination,
    # nawisimi-ocr.exe ya compilado. Por defecto, el de `release` en CARGO_TARGET_DIR o en
    # target\ocr-engine del repositorio.
    [string]$Engine,
    # Carpeta con los tres archivos de modelos, para no descargarlos.
    [string]$ModelsFrom
)

$ErrorActionPreference = 'Stop'
$BaseUrl = 'https://github.com/GreatV/oar-ocr/releases/download/v0.3.0'
$CrtDlls = 'vcruntime140.dll', 'vcruntime140_1.dll', 'msvcp140.dll', 'msvcp140_1.dll'

if (-not $Engine) {
    $targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $PSScriptRoot '..\..\target\ocr-engine' }
    $Engine = Join-Path $targetDir 'release\nawisimi-ocr.exe'
}
if (-not (Test-Path $Engine -PathType Leaf)) {
    throw "No existe $Engine. Compílalo antes: .\engines\nawisimi-ocr\run-cargo.ps1 build --release"
}

New-Item -ItemType Directory -Force $Destination | Out-Null
$Destination = (Resolve-Path $Destination).Path

# --- Motor ----------------------------------------------------------------------------------------
Copy-Item $Engine (Join-Path $Destination 'nawisimi-ocr.exe') -Force

# --- Modelos --------------------------------------------------------------------------------------
$modelsDir = Join-Path $Destination 'models'
New-Item -ItemType Directory -Force $modelsDir | Out-Null
foreach ($line in Get-Content (Join-Path $PSScriptRoot 'models.sha256') | Where-Object { $_.Trim() }) {
    $expected, $name = $line.Trim() -split '\s+', 2
    $target = Join-Path $modelsDir $name
    $hashOf = { param($path) if (Test-Path $path -PathType Leaf) { (Get-FileHash $path -Algorithm SHA256).Hash } }

    if ((& $hashOf $target) -eq $expected) { continue }   # ya está y es el correcto
    if ($ModelsFrom -and (Test-Path (Join-Path $ModelsFrom $name))) {
        Copy-Item (Join-Path $ModelsFrom $name) $target -Force
    } else {
        Invoke-WebRequest "$BaseUrl/$name" -OutFile $target -MaximumRetryCount 3 -RetryIntervalSec 5
    }
    $actual = & $hashOf $target
    if ($actual -ne $expected) {
        Remove-Item $target -Force
        throw "El SHA-256 de $name no coincide (esperado $expected, obtenido $actual). No se instala."
    }
}

# --- Avisos de licencia ---------------------------------------------------------------------------
Copy-Item (Join-Path $PSScriptRoot 'THIRD-PARTY-NOTICES.md') (Join-Path $Destination 'THIRD-PARTY-NOTICES-PaddleOCR.md') -Force

# --- CRT de Visual C++ ------------------------------------------------------------------------------
# La carpeta de redistribuibles de Visual Studio: VCToolsRedistDir si el entorno de compilación la
# fijó y, si no, la de cada instalación que encuentra vswhere. Gana la versión más nueva.
$patterns = @()
if ($env:VCToolsRedistDir) { $patterns += Join-Path $env:VCToolsRedistDir 'x64\Microsoft.VC*.CRT' }
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
if (Test-Path $vswhere) {
    foreach ($root in & $vswhere -products '*' -property installationPath) {
        $patterns += Join-Path $root 'VC\Redist\MSVC\*\x64\Microsoft.VC*.CRT'
    }
}
$crt = $patterns |
    ForEach-Object { Get-ChildItem $_ -Directory -ErrorAction SilentlyContinue } |
    Where-Object { $_.FullName -notmatch 'onecore|debug_nonredist' } |
    Sort-Object { try { [version]$_.Parent.Parent.Name } catch { [version]'0.0' } } -Descending |
    Select-Object -First 1
if (-not $crt) { throw 'No se encontró la carpeta de redistribuibles de Visual C++ (Microsoft.VC*.CRT).' }
foreach ($dll in $CrtDlls) {
    $source = Join-Path $crt.FullName $dll
    if (-not (Test-Path $source)) { throw "Falta $dll en $($crt.FullName)." }
    Copy-Item $source (Join-Path $Destination $dll) -Force
}

# --- Comprobación ------------------------------------------------------------------------------------
# `nawisimi-ocr.exe` importa DirectML.dll (del sistema, no se copia). Un equipo sin ella, como puede
# pasar con un runner de CI, no puede ni arrancar el motor: se avisa y se omite la comprobación en
# vez de romper el release; los equipos de los usuarios (Windows 10 1903 o posterior) sí la tienen.
$directMl = (Test-Path (Join-Path $env:SystemRoot 'System32\DirectML.dll')) -or
    (Test-Path (Join-Path $Destination 'DirectML.dll'))
if ($directMl) {
    $version = & (Join-Path $Destination 'nawisimi-ocr.exe') --version
    if ($LASTEXITCODE -ne 0 -or $version -notmatch '^nawisimi-ocr ') {
        throw 'nawisimi-ocr.exe no arrancó tras copiarlo.'
    }
} else {
    $version = '(no se comprobó que arranque)'
    $warning = 'Este equipo no tiene DirectML.dll en System32: no se comprobó que nawisimi-ocr.exe arranque.'
    if ($env:GITHUB_ACTIONS) { Write-Host "::warning::$warning" } else { Write-Warning $warning }
}
"Motor listo en ${Destination}: $version (CRT de $($crt.FullName))"
