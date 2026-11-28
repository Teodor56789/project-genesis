[CmdletBinding()]
param(
    [ValidateSet('build', 'test', 'clippy')]
    [string]$Action = 'build',

    [string]$GnuBin
)

$ErrorActionPreference = 'Stop'
$engineRoot = Split-Path -Parent $PSScriptRoot
$cargoHome = Join-Path $engineRoot '.toolchain\cargo'
$rustupHome = Join-Path $engineRoot '.toolchain\rustup'
$localCargo = Join-Path $cargoHome 'bin\cargo.exe'
$priorCargoHome = $env:CARGO_HOME
$priorRustupHome = $env:RUSTUP_HOME
$priorPath = $env:Path
$gnuRuntimeFiles = @('libwinpthread-1.dll', 'libgcc_s_seh-1.dll')

Push-Location -LiteralPath $engineRoot
try {
    if ((Test-Path -LiteralPath $localCargo) -and (Test-Path -LiteralPath $rustupHome)) {
        $env:CARGO_HOME = $cargoHome
        $env:RUSTUP_HOME = $rustupHome
        $env:Path = "$(Join-Path $cargoHome 'bin');$env:Path"
        $cargo = $localCargo
    } else {
        $cargo = (Get-Command cargo.exe -ErrorAction Stop).Source
    }

    if (-not $GnuBin) {
        $gcc = Get-Command gcc.exe -ErrorAction SilentlyContinue
        $missingRuntime = if ($gcc) {
            $gccDirectory = Split-Path $gcc.Source
            $gnuRuntimeFiles | Where-Object {
                -not (Test-Path -LiteralPath (Join-Path $gccDirectory $_) -PathType Leaf)
            }
        }
        if ($gcc -and -not $missingRuntime) {
            $GnuBin = Split-Path $gcc.Source
        } elseif (Test-Path -LiteralPath 'C:\msys64\ucrt64\bin\gcc.exe') {
            $GnuBin = 'C:\msys64\ucrt64\bin'
        }
    }
    if ($GnuBin) {
        $GnuBin = (Resolve-Path -LiteralPath $GnuBin).ProviderPath
        foreach ($dependency in @('gcc.exe') + $gnuRuntimeFiles) {
            if (-not (Test-Path -LiteralPath (Join-Path $GnuBin $dependency) -PathType Leaf)) {
                throw "Missing $dependency in $GnuBin. Set -GnuBin to the MSYS2 UCRT64 bin directory."
            }
        }
        $env:Path = "$GnuBin;$env:Path"
    } elseif ($cargo -eq $localCargo) {
        throw 'The workspace GNU toolchain requires a linker. Pass -GnuBin with the MSYS2 UCRT64 bin directory.'
    }

    if ($Action -eq 'clippy') {
        & $cargo clippy --all-targets --offline -- -D warnings
    } else {
        & $cargo $Action --release --offline
    }
    if ($LASTEXITCODE -ne 0) { throw "Cargo $Action failed with exit code $LASTEXITCODE." }
} finally {
    $env:CARGO_HOME = $priorCargoHome
    $env:RUSTUP_HOME = $priorRustupHome
    $env:Path = $priorPath
    Pop-Location
}
