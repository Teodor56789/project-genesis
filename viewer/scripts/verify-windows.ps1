[CmdletBinding()]
param(
    [ValidateSet('vulkan', 'dx12')]
    [string[]]$Backend = @('vulkan', 'dx12')
)

$ErrorActionPreference = 'Stop'
$viewerRoot = Split-Path -Parent $PSScriptRoot
$root = Split-Path -Parent $viewerRoot
$engine = Join-Path $root 'target\release\genesis-engine.exe'
$viewer = Join-Path $viewerRoot 'target\debug\genesis-viewer.exe'
foreach ($file in @($engine, $viewer)) {
    if (-not (Test-Path -LiteralPath $file -PathType Leaf)) { throw "Build $file before verifying the viewer." }
}

$results = Join-Path $root ('runs\viewer-verification-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
$worldDirectory = Join-Path $results 'watershed-verification'
New-Item -ItemType Directory -Path $worldDirectory | Out-Null
$world = Join-Path $worldDirectory 'watershed.genesis'
Write-Host "Results folder $results"

function Read-Tick {
    $cell = & $engine inspect $world --csv | Select-Object -Index 1 -Wait
    if ($LASTEXITCODE -ne 0 -or -not $cell) { throw 'Could not read the published checkpoint.' }
    return [long]($cell.Split(',', 2)[0])
}

function Wait-ForViewerTick($Process, [long]$After) {
    $deadline = [DateTime]::UtcNow.AddSeconds(30)
    do {
        $Process.Refresh()
        if ($Process.HasExited) { throw "Viewer exited early with code $($Process.ExitCode)." }
        if ($Process.MainWindowTitle -match 'Tick (\d+)' -and [long]$Matches[1] -gt $After) {
            return [long]$Matches[1]
        }
        Start-Sleep -Milliseconds 200
    } while ([DateTime]::UtcNow -lt $deadline)
    throw "Viewer never displayed a tick greater than $After."
}

$worker = Start-Process -FilePath $engine -ArgumentList ('new "{0}" --rate 48 --save-secs 1' -f $world) `
    -WindowStyle Hidden -RedirectStandardOutput (Join-Path $results 'worker.txt') `
    -RedirectStandardError (Join-Path $results 'worker-errors.txt') -PassThru
try {
    $deadline = [DateTime]::UtcNow.AddSeconds(5)
    while (-not (Test-Path -LiteralPath $world -PathType Leaf)) {
        if ($worker.HasExited -or [DateTime]::UtcNow -ge $deadline) { throw 'Worker did not publish its first checkpoint.' }
        Start-Sleep -Milliseconds 100
    }
    foreach ($api in $Backend) {
        $log = Join-Path $results "$api.txt"
        $err = Join-Path $results "$api-errors.txt"
        $client = Start-Process -FilePath $viewer -ArgumentList ('--world-dir "{0}" --{1}' -f $results, $api) `
            -WorkingDirectory $viewerRoot -WindowStyle Hidden -RedirectStandardOutput $log -RedirectStandardError $err -PassThru
        try {
            $first = Wait-ForViewerTick $client -1
            $latest = Wait-ForViewerTick $client $first
            if (-not (Select-String -LiteralPath $log -Pattern "^Graphics adapter: .* \($api\)" -Quiet)) {
                throw "The $api adapter was not reported. Check $log and $err."
            }
            if (-not $client.CloseMainWindow() -or -not $client.WaitForExit(8000) -or $client.ExitCode -ne 0) {
                throw "The $api viewer did not close cleanly."
            }
            $deadline = [DateTime]::UtcNow.AddSeconds(5)
            do {
                if ($worker.HasExited) { throw 'The worker exited with the viewer.' }
                $afterClose = Read-Tick
                if ($afterClose -gt $latest) { break }
                Start-Sleep -Milliseconds 150
            } while ([DateTime]::UtcNow -lt $deadline)
            if ($afterClose -le $latest) { throw 'Ticks did not advance after the viewer closed.' }
            Write-Host "$api displayed ticks $first through $latest. Worker continued to $afterClose after the viewer closed."
        } finally {
            if (-not $client.HasExited) { $client.Kill() }
        }
    }
} finally {
    if (-not $worker.HasExited) {
        & $engine pause $world
        if (-not $worker.WaitForExit(5000)) { $worker.Kill() }
    }
}
