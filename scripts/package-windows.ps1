# Run after building and verifying the Windows release executable.
[CmdletBinding()]
param([string]$Executable)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
if (-not $Executable) {
    $Executable = Join-Path $root 'target\release\genesis-engine.exe'
}
if (-not (Test-Path -LiteralPath $Executable -PathType Leaf)) {
    throw 'Build the release executable first or pass its path using -Executable.'
}

$output = Join-Path $root ('runs\package-' + [Guid]::NewGuid().ToString('N'))
$contents = Join-Path $output 'genesis-engine'
New-Item -ItemType Directory -Path $contents | Out-Null
Copy-Item -LiteralPath $Executable -Destination (Join-Path $contents 'genesis-engine.exe')
foreach ($file in @('WINDOWS_QUICKSTART.md', 'LICENSE')) {
    Copy-Item -LiteralPath (Join-Path $root $file) -Destination $contents
}

$archive = Join-Path $output 'genesis-engine-windows.zip'
Compress-Archive -LiteralPath $contents -DestinationPath $archive
$checksum = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
Set-Content -LiteralPath "$archive.sha256" -Encoding ascii -Value "$checksum  genesis-engine-windows.zip"
Write-Output $archive
