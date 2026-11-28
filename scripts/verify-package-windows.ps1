[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [string]$Archive,

    [string]$ExpectedVersion,

    [ValidateRange(12000, 2000000)]
    [int]$SoakTicks = 12000
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$archivePath = (Resolve-Path -LiteralPath $Archive).ProviderPath
$archiveName = Split-Path -Leaf $archivePath
$checksum = (Get-Content -LiteralPath "$archivePath.sha256" -Raw).Trim()
$pattern = '^([0-9a-fA-F]{64})\s+' + [regex]::Escape($archiveName) + '$'
$actualHash = (Get-FileHash -LiteralPath $archivePath -Algorithm SHA256).Hash.ToLowerInvariant()
if ($checksum -notmatch $pattern -or $actualHash -ne $Matches[1]) {
    throw 'The zip and its SHA-256 file do not match.'
}

$expected = @('genesis-engine/genesis-engine.exe', 'genesis-engine/LICENSE', 'genesis-engine/WINDOWS_QUICKSTART.md')
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip = [IO.Compression.ZipFile]::OpenRead($archivePath)
try {
    $names = @($zip.Entries | ForEach-Object FullName)
    if ($names.Count -ne $expected.Count -or (Compare-Object -CaseSensitive $expected $names)) {
        throw 'The zip has unexpected or missing files.'
    }
} finally { $zip.Dispose() }

$run = Join-Path $root ('runs\package-audit-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
$stage = Join-Path $run 'Fresh package extraction'
$log = Join-Path $run 'verification.txt'
New-Item -ItemType Directory -Path $run | Out-Null
Expand-Archive -LiteralPath $archivePath -DestinationPath $stage
$engineFolder = Join-Path $stage 'genesis-engine'
$engine = Join-Path $engineFolder 'genesis-engine.exe'
$originalPath = $env:Path
Write-Host "Audit results $run"
Push-Location -LiteralPath $engineFolder
try {
    $env:Path = "$env:SystemRoot\System32;$env:SystemRoot"
    $version = & $engine --version
    if ($LASTEXITCODE -ne 0) { throw 'The extracted engine did not start.' }
    if ($ExpectedVersion -and $version -cne "genesis-engine $ExpectedVersion") {
        throw "Expected genesis-engine $ExpectedVersion. The archive reports '$version'."
    }
    Set-Content -LiteralPath $log -Value @($version, "SHA-256 $actualHash  $archiveName")
    & (Join-Path $PSScriptRoot 'verify-windows.ps1') -Executable $engine -SoakTicks $SoakTicks *>> $log
    Get-Content -LiteralPath $log -Tail 4
} catch {
    throw "Package audit failed. See $log. $($_.Exception.Message)"
} finally {
    $env:Path = $originalPath
    Pop-Location
}
