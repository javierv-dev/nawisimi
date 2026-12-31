# Arma el paquete MSIX de la edición de Microsoft Store (decisión 0015). Lo usan store.yml y las
# pruebas locales. Necesita WinApp CLI 0.9.0 (`winget install Microsoft.WinAppCli`).
#
#   cargo build --release --locked -p nawisimi --no-default-features
#   .\engines\nawisimi-ocr\run-cargo.ps1 build --release --locked
#   .\packaging\msix\pack.ps1 -Executable target\release\nawisimi.exe
#
# Sin -Certificate sale sin firmar, que es lo que pide la Store: la firma Microsoft. Para instalarlo
# en un equipo de prueba hay que firmarlo con un certificado de desarrollo.
param(
    # nawisimi.exe compilado con --no-default-features.
    [Parameter(Mandatory)][string]$Executable,
    # nawisimi-ocr.exe y carpeta de modelos: ver install-engine.ps1.
    [string]$Engine,
    [string]$ModelsFrom,
    [string]$Certificate,
    [string]$OutputDir = (Join-Path $PSScriptRoot '..\..\target\msix')
)

$ErrorActionPreference = 'Stop'
$env:WINAPP_CLI_TELEMETRY_OPTOUT = '1'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path

# La Store no admite versiones que empiecen por 0 y reserva el cuarto número: 0.4.3 → 1.4.3.0.
$metadata = cargo metadata --no-deps --format-version 1 --manifest-path (Join-Path $root 'Cargo.toml')
if ($LASTEXITCODE -ne 0) { throw "cargo metadata falló ($LASTEXITCODE)" }
$version = ($metadata | ConvertFrom-Json).packages | Where-Object name -eq 'nawisimi' | ForEach-Object version
if ($version -notmatch '^(\d+)\.(\d+)\.(\d+)$') { throw "La versión '$version' no se publica en la Store: no es X.Y.Z." }
$packageVersion = '{0}.{1}.{2}.0' -f ([int]$Matches[1] + 1), $Matches[2], $Matches[3]

# Un nawisimi.exe con los servicios no oficiales incumple la política 10.1.6 de la Store.
$content = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes((Resolve-Path $Executable).Path))
foreach ($hostName in 'translate.googleapis.com', 'speech.platform.bing.com') {
    if ($content.Contains($hostName)) {
        throw "$Executable incluye servicios no oficiales ($hostName). Compílalo con --no-default-features."
    }
}

# La carpeta se arma desde cero: todo lo que contenga termina en el paquete.
New-Item -ItemType Directory -Force $OutputDir | Out-Null
$OutputDir = (Resolve-Path $OutputDir).Path
$layout = Join-Path $OutputDir 'layout'
if (Test-Path $layout) { Remove-Item $layout -Recurse -Force }
New-Item -ItemType Directory $layout | Out-Null
Copy-Item $Executable (Join-Path $layout 'nawisimi.exe')
Copy-Item (Join-Path $PSScriptRoot 'Assets') $layout -Recurse
$engineArguments = @{ Destination = $layout }
if ($Engine) { $engineArguments.Engine = $Engine }
if ($ModelsFrom) { $engineArguments.ModelsFrom = $ModelsFrom }
& (Join-Path $root 'engines\nawisimi-ocr\install-engine.ps1') @engineArguments

$package = Join-Path $OutputDir "nawisimi-$version-store.msix"
# Con [string[]]: `if` devolvería un texto suelto y `@signing` lo pasaría letra por letra.
[string[]]$signing = if ($Certificate) { '--cert', (Resolve-Path $Certificate).Path } else { '--no-sign' }
winapp pack $layout --manifest (Join-Path $PSScriptRoot 'Package.appxmanifest') --version $packageVersion --output $package @signing
if ($LASTEXITCODE -ne 0) { throw "winapp pack falló ($LASTEXITCODE)" }
"Paquete listo: $package (versión $packageVersion)"
