# Run against a built release executable. Results are kept in a new run folder.
[CmdletBinding()]
param(
    [ValidateRange(12000, 2000000)]
    [int]$SoakTicks = 120000,

    [string]$Executable
)

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
if (-not $Executable) {
    $Executable = Join-Path $root 'target\release\genesis-engine.exe'
}
if (-not (Test-Path -LiteralPath $Executable -PathType Leaf)) {
    throw 'Build the release executable or pass an existing engine binary using -Executable.'
}
$exe = (Resolve-Path -LiteralPath $Executable).ProviderPath

$run = Join-Path $root ('runs\verification-' + [Guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory -Path $run | Out-Null
Write-Host "Results folder $run"

function Invoke-Genesis {
    param([string]$Log, [string[]]$Command)
    & $exe @Command | Tee-Object -FilePath (Join-Path $run $Log) | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "Genesis exited with code $LASTEXITCODE during $Log." }
}

function Read-Tick([string]$Checkpoint) {
    $firstCell = & $exe inspect $Checkpoint --csv | Select-Object -Index 1 -Wait
    if ($LASTEXITCODE -ne 0) { throw "Could not read checkpoint $Checkpoint." }
    return [int](($firstCell -split ",", 2)[0])
}

$whole = Join-Path $run 'whole.genesis'
$split = Join-Path $run 'split.genesis'
$memory = Join-Path $run 'memory.genesis'
$background = Join-Path $run 'background.genesis'

Invoke-Genesis 'whole.txt' @('new', $whole, '--seed', '42', '--ticks', '12000')
Invoke-Genesis 'split-first.txt' @('new', $split, '--ticks', '4099')
Invoke-Genesis 'split-second.txt' @('resume', $split, '--ticks', '7901', '--cpu-percent', '3')
$wholeHash = (Get-FileHash -LiteralPath $whole).Hash
$splitHash = (Get-FileHash -LiteralPath $split).Hash
if ($wholeHash -ne $splitHash) { throw 'Split and continuous checkpoints differ.' }
Write-Host "Split and continuous hashes match $wholeHash"

$branch = Join-Path $run "branch.genesis"
Invoke-Genesis "fork.txt" @("fork", $whole, $branch)
if ((Get-FileHash -LiteralPath $branch).Hash -ne $wholeHash) { throw "Fork differs from its source state." }
$collision = Start-Process -FilePath $exe -ArgumentList ('fork "{0}" "{1}"' -f $split, $branch) -WindowStyle Hidden -Wait -PassThru -RedirectStandardError (Join-Path $run "fork-collision.txt")
if ($collision.ExitCode -eq 0 -or (Get-FileHash -LiteralPath $branch).Hash -ne $wholeHash) {
    throw "Fork allowed an existing checkpoint to be overwritten."
}

Invoke-Genesis 'demo-water-map.txt' @('inspect', $branch, '--map')
Invoke-Genesis 'demo-life-map.txt' @('inspect', $branch, '--map', 'life')
$upstreamDemoRoute = @(& $exe inspect $branch --fresh-route 0 20 24 20 | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or $upstreamDemoRoute.Count -eq 0 -or $upstreamDemoRoute[0].meets_wet_threshold -ne 'false') {
    throw 'The reference demo did not exhibit its documented shallow upstream water.'
}
$lowerDemoRoute = @(& $exe inspect $branch --fresh-route 5 20 24 20 | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or $lowerDemoRoute.Count -eq 0 -or
    ($lowerDemoRoute | Where-Object meets_wet_threshold -ne 'true')) {
    throw 'The reference demo lower river was disconnected from its lake.'
}
$overview = Join-Path $run 'demo overview.html'
Invoke-Genesis 'demo-export.txt' @('inspect', $branch, '--html', $overview)
if (-not (Select-String -LiteralPath $overview -Pattern 'tick: 12000n, day: 125n, population: [1-9][0-9]*' -Quiet) -or
    (Get-FileHash -LiteralPath $branch).Hash -ne $wholeHash) {
    throw 'The demo overview did not contain the expected day and life or changed the checkpoint.'
}
Invoke-Genesis 'demo-resume.txt' @('resume', $branch, '--ticks', '96')
if ((Read-Tick $branch) -ne 12096 -or (Get-FileHash -LiteralPath $whole).Hash -ne $wholeHash) {
    throw 'The reference demo did not advance its branch by one day or changed the source.'
}

Invoke-Genesis 'memory.txt' @('new', $memory, '--memory-mib', '1', '--ticks', '10000')
if (-not (Select-String -LiteralPath (Join-Path $run 'memory.txt') -Pattern 'paused at memory budget. Saved tick 0.' -SimpleMatch -Quiet)) {
    throw 'Memory budget did not produce the expected pre-tick pause.'
}
Invoke-Genesis 'memory-resume.txt' @('resume', $memory, '--ticks', '1')
if (-not (Select-String -LiteralPath (Join-Path $run 'memory-resume.txt') -Pattern 'Saved tick 1.' -SimpleMatch -Quiet)) {
    throw 'Memory-budget checkpoint failed to resume.'
}

$backgroundLog = Join-Path $run 'background.txt'
$backgroundError = Join-Path $run 'background-error.txt'
Invoke-Genesis "cpu-initial.txt" @("cpu", $background, "busy")
$process = Start-Process -FilePath $exe -ArgumentList ('new "{0}" --rate 60 --save-secs 1 --auto-idle-secs 1' -f $background) -WindowStyle Hidden -PassThru -RedirectStandardOutput $backgroundLog -RedirectStandardError $backgroundError
function Wait-Profile([string]$Pattern) {
    $until = [DateTime]::UtcNow.AddSeconds(5)
    while (-not (Select-String -LiteralPath $backgroundLog -Pattern $Pattern -Quiet)) {
        if ($process.HasExited -or [DateTime]::UtcNow -ge $until) {
            throw "CPU profile not observed: $Pattern"
        }
        Start-Sleep -Milliseconds 50
    }
}

try {
    $deadline = [DateTime]::UtcNow.AddSeconds(10)
    while (-not (Test-Path -LiteralPath $background -PathType Leaf)) {
        if ($process.HasExited -or [DateTime]::UtcNow -ge $deadline) { throw 'Background checkpoint failed to appear.' }
        Start-Sleep -Milliseconds 50
    }

    # Reopen snapshots while the writer is still active and wait for an autosave.
    do {
        $observedTick = Read-Tick $background
        if ($observedTick -eq 0) { Start-Sleep -Milliseconds 100 }
    } while ($observedTick -eq 0 -and -not $process.HasExited -and [DateTime]::UtcNow -lt $deadline)
    if ($observedTick -eq 0 -or $process.HasExited) { throw 'Did not observe an autosave while the process was running.' }

    Wait-Profile 'CPU profile busy \(busy mode\), target 10%'
    Invoke-Genesis "cpu-idle.txt" @("cpu", $background, "idle")
    Wait-Profile 'CPU profile idle \(idle mode\), target 50%'
    Invoke-Genesis "cpu-auto.txt" @("cpu", $background, "auto")
    Wait-Profile 'CPU profile (busy|idle) \(auto mode\)'
    Invoke-Genesis "cpu-busy.txt" @("cpu", $background, "busy")
    $expectedBusy = 'CPU profile busy \(busy mode\), target 10%'
    $until = [DateTime]::UtcNow.AddSeconds(5)
    while (@(Select-String -LiteralPath $backgroundLog -Pattern $expectedBusy).Count -lt 2) {
        if ($process.HasExited -or [DateTime]::UtcNow -ge $until) { throw "Worker did not return to Busy mode." }
        Start-Sleep -Milliseconds 50
    }

    $watchLog = Join-Path $run "watcher.txt"
    $watcher = Start-Process -FilePath $exe -ArgumentList ('watch "{0}" salt' -f $background) -WindowStyle Hidden -PassThru -RedirectStandardOutput $watchLog -RedirectStandardError (Join-Path $run "watcher-error.txt")
    try {
        $until = [DateTime]::UtcNow.AddSeconds(10)
        while (@(Select-String -LiteralPath $watchLog -Pattern "^Tick [0-9]+").Count -lt 2) {
            if ($watcher.HasExited -or [DateTime]::UtcNow -ge $until) { throw "Watcher did not display two snapshots." }
            Start-Sleep -Milliseconds 100
        }
    } finally {
        if (!$watcher.HasExited) { $watcher.Kill() }
        if (!$watcher.WaitForExit(5000)) { throw "Watcher did not exit." }
    }
    $closedAt = Read-Tick $background
    $until = [DateTime]::UtcNow.AddSeconds(5)
    while ((Read-Tick $background) -le $closedAt) {
        if ($process.HasExited -or [DateTime]::UtcNow -ge $until) { throw "Worker stopped when the watcher closed." }
        Start-Sleep -Milliseconds 100
    }

    $second = Start-Process -FilePath $exe -ArgumentList ('resume "{0}" --ticks 0' -f $background) -WindowStyle Hidden -Wait -PassThru -RedirectStandardError (Join-Path $run 'second-writer.txt')
    if ($second.ExitCode -eq 0 -or -not (Select-String -LiteralPath (Join-Path $run 'second-writer.txt') -Pattern 'checkpoint already has a writer' -SimpleMatch -Quiet)) {
        throw 'The second writer was not rejected by the session lock.'
    }
} finally {
    if (-not $process.HasExited) {
        & $exe pause $background | Set-Content -LiteralPath (Join-Path $run "pause.txt")
        $pauseResult = $LASTEXITCODE
        if ($pauseResult -ne 0) { New-Item -ItemType File -Path "$background.pause" -Force | Out-Null }
        if (-not $process.WaitForExit(5000)) {
            $process.Kill()
            throw 'Background pause timed out.'
        }
        if ($pauseResult -ne 0) { throw "The pause command failed." }
    }
}
if ($process.ExitCode -ne 0 -or (Test-Path -LiteralPath "$background.pause") -or -not (Select-String -LiteralPath $backgroundLog -Pattern 'paused by request' -SimpleMatch -Quiet)) {
    throw 'Background process failed to checkpoint and acknowledge the pause.'
}
Invoke-Genesis 'background-inspect.txt' @('inspect', $background)

$interrupted = Join-Path $run "interrupted.genesis"
$child = Start-Process -FilePath $exe -ArgumentList ('new "{0}" --rate 60 --save-secs 1' -f $interrupted) -WindowStyle Hidden -PassThru -RedirectStandardOutput (Join-Path $run "interrupted.txt") -RedirectStandardError (Join-Path $run "interrupted-error.txt")
try {
    $until = [DateTime]::UtcNow.AddSeconds(10)
    while (!(Test-Path -LiteralPath $interrupted) -or (Read-Tick $interrupted) -eq 0) {
        if ($child.HasExited -or [DateTime]::UtcNow -ge $until) { throw "Interruption fixture did not finish an autosave." }
        Start-Sleep -Milliseconds 50
    }
} finally {
    # Deliberately terminate this test-only worker to verify recovery without a clean pause.
    if (!$child.HasExited) { $child.Kill() }
    if (!$child.WaitForExit(5000)) { throw "The interruption fixture did not exit." }
}
$restartTick = Read-Tick $interrupted
if ($restartTick -le 0 -or $restartTick -ge 12000) { throw "Unexpected recovery tick $restartTick." }
Invoke-Genesis "interrupted-resume.txt" @("resume", $interrupted, "--ticks", "$(12000 - $restartTick)")
if ((Get-FileHash -LiteralPath $interrupted).Hash -ne $wholeHash) {
    throw "Resume after interruption produced a different checkpoint."
}
Write-Host "Resumed an interrupted worker from tick $restartTick."

$soak = Join-Path $run 'soak.genesis'
Invoke-Genesis 'soak.txt' @('new', $soak, '--ticks', "$SoakTicks")
& $exe inspect $soak --csv | Set-Content -Encoding utf8 -LiteralPath (Join-Path $run 'soak.csv')
if ($LASTEXITCODE -ne 0) { throw 'Soak snapshot failed to export.' }
$snapshot = @(Import-Csv -LiteralPath (Join-Path $run "soak.csv"))
if ($snapshot.Count -ne 2560) { throw "The watershed snapshot has the wrong size." }
$lake = $snapshot | Where-Object { $_.x -eq 24 -and $_.y -eq 20 }
$coast = $snapshot | Where-Object { $_.x -eq 52 -and $_.y -eq 20 }
if ([double]$lake.surface_depth_m -lt 4 -or [double]$lake.surface_salinity_kg_m3 -ge 0.5 -or [double]$coast.surface_salinity_kg_m3 -le 20) {
    throw "The soak run did not retain both freshwater and marine water."
}
$beforeMaps = (Get-FileHash -LiteralPath $soak).Hash
foreach ($layer in "water", "salt", "cave", "life") {
    $output = @(& $exe inspect $soak --map $layer)
    if ($LASTEXITCODE -ne 0 -or $output.Count -lt 40 -or ($output[-40..-1] | Where-Object Length -ne 64)) {
        throw "Unexpected $layer map."
    }
    $output | Set-Content -Encoding utf8 -LiteralPath (Join-Path $run "map-$layer.txt")
}
$budgetCsv = Join-Path $run "daily-budget.csv"
& $exe inspect $soak --budget | Set-Content -Encoding utf8 -LiteralPath $budgetCsv
if ($LASTEXITCODE -ne 0) { throw "Could not export a daily budget." }
$budget = @(Import-Csv -LiteralPath $budgetCsv)
if ($budget.Count -ne 2560 -or [int]$budget[0].start_tick -ne $SoakTicks -or [int]$budget[0].end_tick -ne ($SoakTicks + 96)) {
    throw "The daily budget has the wrong dimensions or tick interval."
}
foreach ($record in $budget) {
    foreach ($layer in "surface", "ground", "vapor", "cave") {
        $waterError = $layer + "_balance_error_m3"
        $saltError = $layer + "_balance_error_salt_kg"
        if ([math]::Abs([double]$record.$waterError) -gt 1e-7 -or [math]::Abs([double]$record.$saltError) -gt 1e-5) {
            throw "The $layer budget did not reconcile at ($($record.x), $($record.y))."
        }
    }
}
if ((Get-FileHash -LiteralPath $soak).Hash -ne $beforeMaps) { throw "A read-only inspection changed the checkpoint." }

$nutrient = Join-Path $run "nutrient.genesis"
$nutrientSplit = Join-Path $run "nutrient-split.genesis"
Invoke-Genesis "nutrient.txt" @("new", $nutrient, "--nutrients", "--ticks", "4000")
Invoke-Genesis "nutrient-first.txt" @("new", $nutrientSplit, "--nutrients", "--ticks", "1043")
Invoke-Genesis "nutrient-resume.txt" @("resume", $nutrientSplit, "--ticks", "2957")
if ((Get-FileHash -LiteralPath $nutrient).Hash -ne (Get-FileHash -LiteralPath $nutrientSplit).Hash) {
    throw "Nutrient-cycle checkpoint did not replay."
}
$nutrientBudget = & $exe inspect $nutrient --budget | Select-Object -First 1 -Wait
if ($LASTEXITCODE -ne 0 -or $nutrientBudget -notmatch "surface_biological_nutrient_kg") {
    throw "Nutrient-cycle budget did not report biological transfer."
}

$coupled = Join-Path $run "coupled.genesis"
$coupledSplit = Join-Path $run "coupled-split.genesis"
$options = @("--atmosphere", "--geomorphology", "--nutrients", "--founding-air-pressure-pa", "82000", "--founding-o2-ppm", "120000", "--founding-co2-ppm", "2100")
Invoke-Genesis "coupled.txt" (@("new", $coupled, "--ticks", "1400") + $options)
Invoke-Genesis "coupled-first.txt" (@("new", $coupledSplit, "--ticks", "541") + $options)
Invoke-Genesis "coupled-resume.txt" @("resume", $coupledSplit, "--ticks", "859")
if ((Get-FileHash -LiteralPath $coupled).Hash -ne (Get-FileHash -LiteralPath $coupledSplit).Hash) {
    throw "Coupled atmosphere, terrain and nutrient state did not replay."
}
$coupledCells = @(& $exe inspect $coupled --csv | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or $coupledCells.Count -ne 2560) { throw "Could not inspect the coupled watershed." }
$cell = $coupledCells[0]
$fractions = [double]$cell.wet_n2_fraction + [double]$cell.wet_o2_fraction + [double]$cell.wet_co2_fraction + [double]$cell.water_vapor_fraction
if ([math]::Abs($fractions - 1.0) -gt 1e-10 -or [double]$cell.air_pressure_pa -lt 82000) {
    throw "Wet gas fractions or pressure failed validation."
}
if (-not ($coupledCells | Where-Object { [double]$_.elevation_change_m -ne 0.0 } | Select-Object -First 1)) {
    throw "The evolving bed did not change."
}

$tectonic = Join-Path $run "tectonic.genesis"
Invoke-Genesis "tectonic.txt" @("new", $tectonic, "--tectonics", "--geomorphology", "--seed", "0", "--ticks", "960")
if (-not (Select-String -LiteralPath (Join-Path $run "tectonic.txt") -Pattern "ruptures 0" -SimpleMatch -Quiet)) {
    throw "New reference fault should remain quiet through the short verification interval."
}
$before = (Get-FileHash -LiteralPath $tectonic).Hash
$basins = @(& $exe inspect $tectonic --basins | ConvertFrom-Csv)
$basinsExitCode = $LASTEXITCODE
$lake = $basins | Where-Object { $_.bottom_x -eq 24 -and $_.bottom_y -eq 20 } | Select-Object -First 1
if ($basinsExitCode -ne 0 -or -not $lake -or [double]$lake.capacity_m3 -le 0 -or
    $lake.coast_x -ne '63' -or ($lake.spill_x -eq $lake.bottom_x -and $lake.spill_y -eq $lake.bottom_y)) {
    throw "The current terrain did not expose the founding depression."
}
$terrain = @(& $exe inspect $tectonic --csv | ConvertFrom-Csv)
$spill = $terrain | Where-Object { $_.x -eq $lake.spill_x -and $_.y -eq $lake.spill_y } | Select-Object -First 1
if ($LASTEXITCODE -ne 0 -or -not $spill -or [math]::Abs([double]$spill.elevation_m - [double]$lake.spill_m) -gt 2e-6) {
    throw "The reported spill cell disagrees with the terrain."
}
$changes = @(& $exe inspect $tectonic --basin-changes $tectonic | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or $changes.Count -ne $basins.Count -or
    ($changes | Where-Object {
        $_.geometry -ne 'persisted' -or $_.route_changed -ne 'false' -or $_.wet_change -or
        [double]$_.overlap_m2 -ne [double]$_.before_area_m2 -or
        [double]$_.overlap_m2 -ne [double]$_.after_area_m2
    })) {
    throw "Basin comparison reported a false transition on the same checkpoint."
}
if ((Get-FileHash -LiteralPath $tectonic).Hash -ne $before) { throw "Basin inspection changed the checkpoint." }

$volcano = Join-Path $run "volcano.genesis"
$volcanoSplit = Join-Path $run "volcano-split.genesis"
Invoke-Genesis "volcano.txt" @("new", $volcano, "--volcanism", "--geomorphology", "--seed", "0", "--ticks", "12000")
Invoke-Genesis "volcano-split.txt" @("new", $volcanoSplit, "--volcanism", "--geomorphology", "--seed", "0", "--ticks", "960")
Invoke-Genesis "volcano-resumed.txt" @("resume", $volcanoSplit, "--ticks", "11040")
if ((Get-FileHash -LiteralPath $volcano).Hash -ne (Get-FileHash -LiteralPath $volcanoSplit).Hash) {
    throw "Volcanic replay changed the final checkpoint."
}
$volcanoCells = @(& $exe inspect $volcano --csv | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or -not ($volcanoCells | Where-Object { [double]$_.volcanic_rock_height_m -gt 0 })) {
    throw "Seed 0 did not expose its volcanic deposit."
}
if (-not (Select-String -LiteralPath (Join-Path $run "volcano.txt") -Pattern "extrusion steps [1-9][0-9]*")) {
    throw "Seed 0 did not extrude magma."
}

$physical = Join-Path $run "seasonal-slopes.genesis"
Invoke-Genesis "seasonal-slopes.txt" @("new", $physical, "--seed", "0", "--landslides", "--nutrients", "--tectonics", "--volcanism", "--seasons", "--ticks", "9216")
$physicalLog = Join-Path $run "seasonal-slopes.txt"
if (-not (Select-String -LiteralPath $physicalLog -Pattern "14.45 h daylight" -SimpleMatch -Quiet) -or
    -not (Select-String -LiteralPath $physicalLog -Pattern "Slopes | transfers 0" -SimpleMatch -Quiet)) {
    throw "Combined seasonal and slope modes did not report the expected solstice and quiet terrain."
}

$vegetation = Join-Path $run "vegetation.genesis"
$barren = Join-Path $run "barren.genesis"
Invoke-Genesis "vegetation.txt" @("new", $vegetation, "--vegetation", "--seasons", "--ticks", "1920")
Invoke-Genesis "barren.txt" @("new", $barren, "--vegetation", "--no-life", "--ticks", "1920")
$knownCover = 1 - [math]::Exp(-0.25 / 12)
$covered = @(& $exe inspect $vegetation --csv | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or
    -not ($covered | Where-Object { [double]$_.canopy_fraction -gt $knownCover * 1.01 }) -or
    -not ($covered | Where-Object { [double]$_.canopy_fraction -gt 0 -and [double]$_.canopy_fraction -lt $knownCover * 0.99 })) {
    throw "The seeded vegetation did not diverge with its local watershed conditions."
}
if (-not (Select-String -LiteralPath (Join-Path $run "barren.txt") -Pattern "Canopy | cover area equivalent 0.00" -SimpleMatch -Quiet)) {
    throw "The lifeless control developed vegetation."
}

$lava = Join-Path $run "lava.genesis"
Invoke-Genesis "lava.txt" @("new", $lava, "--seed", "0", "--lava-flow", "--geomorphology", "--ticks", "12000")
$lavaCells = @(& $exe inspect $lava --csv | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or
    @($lavaCells | Where-Object { [double]$_.volcanic_rock_height_m -ge 0.001 }).Count -lt 2) {
    throw "Lava did not produce a deposit outside the vent."
}

$tide = Join-Path $run "tide.genesis"
Invoke-Genesis "tide.txt" @("new", $tide, "--tides", "--karst", "--nutrients", "--ticks", "576")
$shoreRecords = @(& $exe inspect $tide --budget | ConvertFrom-Csv | Where-Object { [double]$_.offshore_exchange_m3 -ne 0 })
if ($LASTEXITCODE -ne 0 -or $shoreRecords.Count -ne 40 -or ($shoreRecords | Where-Object { $_.x -ne 63 })) {
    throw "Offshore exchanges did not stay on the east edge."
}
$caveCells = @(& $exe inspect $tide --csv | ConvertFrom-Csv)
$spring = $caveCells | Where-Object { $_.x -eq 47 -and $_.y -eq 20 }
if ($LASTEXITCODE -ne 0 -or -not ($caveCells | Where-Object { [double]$_.karst_dissolved_wall_volume_m3 -gt 0 }) -or
    -not $spring -or [double]$spring.surface_calcium_mol_m2 -le 0) {
    throw "Carbonate dissolution or mineral transport through the spring is missing."
}
if (@($caveCells | Where-Object { $_.cave_ph -and [double]$_.cave_ph -gt 0 -and
        [double]$_.cave_ph -lt 14 -and [double]$_.cave_calcite_saturation_ratio -gt 0 }).Count -ne 23) {
    throw "Cave chemistry readings are missing or out of range."
}

$heat = Join-Path $run "heat.genesis"
Invoke-Genesis "heat.txt" @("new", $heat, "--greenhouse", "--founding-co2-ppm", "1000", "--ice", "--seasons", "--vegetation", "--tides", "--thermal-wind", "--ticks", "1152")
$heatCells = @(& $exe inspect $heat --csv | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or $heatCells.Count -ne 2560 -or
    -not ($heatCells[0].PSObject.Properties.Name -contains "ice_water_equivalent_m") -or
    -not ($heatCells | Where-Object { [double]$_.co2_longwave_adjustment_w_m2 -gt 3.0 }) -or
    -not ($heatCells | Where-Object { [math]::Abs([double]$_.air_temp_k - [double]$_.surface_temp_k) -gt 5.0 })) {
    throw "The local heat fields are missing or do not respond to forcing."
}
if (-not ($heatCells | Where-Object { [double]$_.south_vapor_drift_fraction_per_tick -gt 0 }) -or
    -not ($heatCells | Where-Object { [double]$_.south_vapor_drift_fraction_per_tick -lt 0 })) {
    throw "Thermal wind did not produce both northward and southward vapor drift."
}

foreach ($layer in @("terrain", "plants", "heat", "ice")) {
    $output = @(& $exe inspect $heat --map $layer)
    if ($LASTEXITCODE -ne 0 -or @($output | Where-Object { $_ -match '^[.:+#*1234v^\-]{64}$' }).Count -ne 40) {
        throw "Unexpected $layer map."
    }
}

$fallingRain = Join-Path $run "falling-rain.genesis"
$rainSplit = Join-Path $run "falling-rain-split.genesis"
$rainOptions = @("--rain-recycling", "--thermal-wind", "--seasons")
Invoke-Genesis "falling-rain.txt" (@("new", $fallingRain, "--ticks", "1152") + $rainOptions)
Invoke-Genesis "falling-rain-split.txt" (@("new", $rainSplit, "--ticks", "503") + $rainOptions)
Invoke-Genesis "falling-rain-resume.txt" @("resume", $rainSplit, "--ticks", "649")
if ((Get-FileHash -LiteralPath $fallingRain).Hash -ne (Get-FileHash -LiteralPath $rainSplit).Hash) {
    throw "Falling rain replay changed the checkpoint."
}
$rainBudget = @(& $exe inspect $fallingRain --budget | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or $rainBudget.Count -ne 2560 -or
    -not ($rainBudget | Where-Object { [double]$_.upper_air_rain_evaporated_m3 -gt 0 }) -or
    ($rainBudget | Where-Object {
        [math]::Abs([double]$_.upper_air_balance_error_m3) -gt 1e-6 -or
        [math]::Abs([double]$_.vapor_balance_error_m3) -gt 1e-6 -or
        [double]$_.upper_air_rain_evaporated_m3 -gt [double]$_.upper_air_rain_m3
    })) {
    throw "Falling rain did not reconcile across both air layers."
}

$finiteRain = Join-Path $run "finite-rain.genesis"
$finiteSplit = Join-Path $run "finite-rain-split.genesis"
$finiteOptions = $rainOptions + @('--finite-rain-evaporation')
Invoke-Genesis "finite-rain.txt" (@('new', $finiteRain, '--ticks', '1152') + $finiteOptions)
Invoke-Genesis "finite-rain-split.txt" (@('new', $finiteSplit, '--ticks', '503') + $finiteOptions)
Invoke-Genesis "finite-rain-resume.txt" @('resume', $finiteSplit, '--ticks', '649')
$finiteBudget = @(& $exe inspect $finiteRain --budget | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or $finiteBudget.Count -ne 2560 -or
    (Get-FileHash -LiteralPath $finiteRain).Hash -ne (Get-FileHash -LiteralPath $finiteSplit).Hash -or
    -not ($finiteBudget | Where-Object {
        [double]$_.upper_air_rain_evaporated_m3 -gt 0 -and
        [double]$_.upper_air_rain_evaporated_m3 -lt [double]$_.upper_air_rain_m3
    }) -or
    ($finiteBudget | Where-Object {
        [math]::Abs([double]$_.upper_air_balance_error_m3) -gt 1e-6 -or
        [math]::Abs([double]$_.vapor_balance_error_m3) -gt 1e-6 -or
        [math]::Abs([double]$_.surface_balance_error_m3) -gt 1e-6
    })) {
    throw "Finite rain replay or its water budget did not reconcile."
}

$momentum = Join-Path $run "air-momentum.genesis"
Invoke-Genesis "air-momentum.txt" @("new", $momentum, "--air-momentum", "--rain-recycling", "--seasons", "--ticks", "576")
$windCells = @(& $exe inspect $momentum --csv | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or $windCells.Count -ne 2560 -or
    -not ($windCells | Where-Object { [math]::Abs([double]$_.wind_east_m_s) -gt 1e-6 }) -or
    -not ($windCells | Where-Object { [math]::Abs([double]$_.wind_south_m_s) -gt 1e-6 })) {
    throw "Pressure-driven motion did not report a two-dimensional wind field."
}
$windBudget = @(& $exe inspect $momentum --budget | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or $windBudget.Count -ne 2560 -or
    ($windBudget | Where-Object { [math]::Abs([double]$_.vapor_balance_error_m3) -gt 1e-6 })) {
    throw "Pressure-driven vapor transport did not balance."
}

$windHeat = Join-Path $run "wind-heat.genesis"
Invoke-Genesis "wind-heat.txt" @("new", $windHeat, "--air-heat-transport", "--rain-recycling", "--seasons", "--ticks", "576")
$windHeatBudget = @(& $exe inspect $windHeat --budget | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or $windHeatBudget.Count -ne 2560) {
    throw "The wind sensible-heat budget is incomplete."
}
$heatTransfers = @($windHeatBudget | ForEach-Object { [double]$_.wind_sensible_heat_j })
$heatNet = ($heatTransfers | Measure-Object -Sum).Sum
$heatMagnitude = ($heatTransfers | ForEach-Object { [math]::Abs($_) } | Measure-Object -Sum).Sum
if ($heatMagnitude -le 0 -or [math]::Abs($heatNet) -gt 1e-9 * $heatMagnitude) {
    throw "Wind sensible-heat transfers did not balance."
}

$windGases = Join-Path $run "wind-gases.genesis"
$windGasesSplit = Join-Path $run "wind-gases-split.genesis"
$gasOptions = @("--air-gas-transport", "--rain-recycling", "--seasons", "--founding-co2-ppm", "800")
Invoke-Genesis "wind-gases.txt" (@("new", $windGases, "--ticks", "576") + $gasOptions)
Invoke-Genesis "wind-gases-split.txt" (@("new", $windGasesSplit, "--ticks", "173") + $gasOptions)
Invoke-Genesis "wind-gases-resume.txt" @("resume", $windGasesSplit, "--ticks", "403")
if ((Get-FileHash -LiteralPath $windGases).Hash -ne (Get-FileHash -LiteralPath $windGasesSplit).Hash) {
    throw "Dry gas transport replay changed the checkpoint."
}
$windGasBudget = @(& $exe inspect $windGases --budget | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or $windGasBudget.Count -ne 2560) {
    throw "The wind dry gas budget is incomplete."
}
foreach ($species in @("n2", "o2", "co2")) {
    $transfers = @($windGasBudget | ForEach-Object { [double]$_."wind_${species}_mol" })
    $net = ($transfers | Measure-Object -Sum).Sum
    $magnitude = ($transfers | ForEach-Object { [math]::Abs($_) } | Measure-Object -Sum).Sum
    if ($magnitude -le 0 -or [math]::Abs($net) -gt 1e-9 * $magnitude) {
        throw "Wind $species transfers did not balance."
    }
}

$circulation = Join-Path $run "air-circulation.genesis"
$circulationSplit = Join-Path $run "air-circulation-split.genesis"
$circulationOptions = @("--air-circulation", "--seasons", "--founding-co2-ppm", "800")
Invoke-Genesis "air-circulation.txt" (@("new", $circulation, "--ticks", "576") + $circulationOptions)
Invoke-Genesis "air-circulation-split.txt" (@("new", $circulationSplit, "--ticks", "173") + $circulationOptions)
Invoke-Genesis "air-circulation-resume.txt" @("resume", $circulationSplit, "--ticks", "403")
if ((Get-FileHash -LiteralPath $circulation).Hash -ne (Get-FileHash -LiteralPath $circulationSplit).Hash) {
    throw "Wind-driven circulation replay changed the checkpoint."
}
$airBudget = @(& $exe inspect $circulation --budget | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or $airBudget.Count -ne 2560 -or
    -not ($airBudget | Where-Object { [double]$_.wind_vertical_vapor_m3 -gt 1e-6 }) -or
    -not ($airBudget | Where-Object { [double]$_.wind_vertical_vapor_m3 -lt -1e-6 }) -or
    ($airBudget | Where-Object {
        [math]::Abs([double]$_.upper_air_balance_error_m3) -gt 1e-6 -or
        [math]::Abs([double]$_.vapor_balance_error_m3) -gt 1e-6
    })) {
    throw "Wind-driven circulation did not reconcile water in both air layers."
}
$routedUpperVapor = @($airBudget | ForEach-Object { [double]$_.upper_air_routed_m3 })
$netUpperVapor = ($routedUpperVapor | Measure-Object -Sum).Sum
$grossUpperVapor = ($routedUpperVapor | ForEach-Object { [math]::Abs($_) } | Measure-Object -Sum).Sum
if ($grossUpperVapor -le 0 -or [math]::Abs($netUpperVapor) -gt 1e-9 * $grossUpperVapor) {
    throw "Upper return-flow transfers did not balance."
}

$clouds = Join-Path $run "warm-clouds.genesis"
$cloudsSplit = Join-Path $run "warm-clouds-split.genesis"
Invoke-Genesis "warm-clouds.txt" @("new", $clouds, "--warm-clouds", "--seasons", "--ticks", "2400")
Invoke-Genesis "warm-clouds-split.txt" @("new", $cloudsSplit, "--warm-clouds", "--seasons", "--ticks", "2101")
Invoke-Genesis "warm-clouds-resume.txt" @("resume", $cloudsSplit, "--ticks", "299")
if ((Get-FileHash -LiteralPath $clouds).Hash -ne (Get-FileHash -LiteralPath $cloudsSplit).Hash) {
    throw "Warm-cloud replay changed the checkpoint."
}
$cloudBudget = @(& $exe inspect $clouds --budget | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or $cloudBudget.Count -ne 2560 -or
    -not ($cloudBudget | Where-Object { [double]$_.cloud_final_m3 -gt 0 }) -or
    -not ($cloudBudget | Where-Object { [double]$_.upper_air_rain_m3 -gt [double]$_.upper_air_rain_evaporated_m3 }) -or
    ($cloudBudget | Where-Object {
        [math]::Abs([double]$_.cloud_balance_error_m3) -gt 1e-6 -or
        [math]::Abs([double]$_.upper_air_balance_error_m3) -gt 1e-6 -or
        [math]::Abs([double]$_.vapor_balance_error_m3) -gt 1e-6 -or
        [math]::Abs([double]$_.surface_balance_error_m3) -gt 1e-6
    })) {
    throw "Warm-cloud transfers did not reconcile cloud water, vapor and surface rain."
}
$cloudRouting = @($cloudBudget | ForEach-Object { [double]$_.cloud_routed_m3 })
$netCloudRouting = ($cloudRouting | Measure-Object -Sum).Sum
$grossCloudRouting = ($cloudRouting | ForEach-Object { [math]::Abs($_) } | Measure-Object -Sum).Sum
if ($grossCloudRouting -le 0 -or [math]::Abs($netCloudRouting) -gt 1e-9 * $grossCloudRouting) {
    throw "Cloud water transport did not balance."
}

$shade = Join-Path $run "cloud-shading.genesis"
$shadeSplit = Join-Path $run "cloud-shading-split.genesis"
Invoke-Genesis "cloud-shading.txt" @("new", $shade, "--cloud-shading", "--seasons", "--ticks", "2400")
Invoke-Genesis "cloud-shading-split.txt" @("new", $shadeSplit, "--cloud-shading", "--seasons", "--ticks", "2101")
Invoke-Genesis "cloud-shading-resume.txt" @("resume", $shadeSplit, "--ticks", "299")
if ((Get-FileHash -LiteralPath $shade).Hash -ne (Get-FileHash -LiteralPath $shadeSplit).Hash) {
    throw "Cloud shading replay changed the checkpoint."
}
$shadeBudget = @(& $exe inspect $shade --budget | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or $shadeBudget.Count -ne 2560 -or
    -not ($shadeBudget | Where-Object { [double]$_.cloud_reflected_shortwave_j -gt 0 }) -or
    ($shadeBudget | Where-Object {
        [double]$_.cloud_reflected_shortwave_j -lt 0 -or
        [math]::Abs([double]$_.cloud_balance_error_m3) -gt 1e-6
    })) {
    throw "Cloud shade did not report reflected sunlight and a balanced liquid cloud ledger."
}

$infrared = Join-Path $run "cloud-infrared.genesis"
$infraredSplit = Join-Path $run "cloud-infrared-split.genesis"
Invoke-Genesis "cloud-infrared.txt" @("new", $infrared, "--cloud-infrared", "--seasons", "--ticks", "2400")
Invoke-Genesis "cloud-infrared-split.txt" @("new", $infraredSplit, "--cloud-infrared", "--seasons", "--ticks", "2101")
Invoke-Genesis "cloud-infrared-resume.txt" @("resume", $infraredSplit, "--ticks", "299")
if ((Get-FileHash -LiteralPath $infrared).Hash -ne (Get-FileHash -LiteralPath $infraredSplit).Hash) {
    throw "Cloud infrared replay changed the checkpoint."
}
$infraredBudget = @(& $exe inspect $infrared --budget | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or $infraredBudget.Count -ne 2560 -or
    -not ($infraredBudget | Where-Object {
        [math]::Abs([double]$_.cloud_net_longwave_j) -gt 0 -and [double]$_.sky_net_longwave_j -lt 0
    }) -or
    ($infraredBudget | Where-Object {
        [math]::Abs([double]$_.cloud_balance_error_m3) -gt 1e-6
    })) {
    throw "Cloud infrared exchange did not report sky and cloud energy transfers with a balanced liquid cloud ledger."
}

$regional = Join-Path $run "regional-air.genesis"
$regionalSplit = Join-Path $run "regional-air-split.genesis"
Invoke-Genesis "regional-air.txt" @("new", $regional, "--regional-air", "--seasons", "--ticks", "2400")
Invoke-Genesis "regional-air-split.txt" @("new", $regionalSplit, "--regional-air", "--seasons", "--ticks", "2101")
Invoke-Genesis "regional-air-resume.txt" @("resume", $regionalSplit, "--ticks", "299")
if ((Get-FileHash -LiteralPath $regional).Hash -ne (Get-FileHash -LiteralPath $regionalSplit).Hash) {
    throw "Regional-air replay changed the checkpoint."
}
$regionalBudget = @(& $exe inspect $regional --budget | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or $regionalBudget.Count -ne 2560 -or
    -not ($regionalBudget | Where-Object {
        [math]::Abs([double]$_.regional_vapor_m3) -gt 0 -and [math]::Abs([double]$_.regional_sensible_j) -gt 0
    }) -or
    ($regionalBudget | Where-Object {
        ([int]$_.x -ne 63 -and ([double]$_.regional_vapor_m3 -ne 0 -or [double]$_.regional_cloud_m3 -ne 0)) -or
        [math]::Abs([double]$_.cloud_balance_error_m3) -gt 1e-6 -or
        [math]::Abs([double]$_.upper_air_balance_error_m3) -gt 1e-6
    })) {
    throw "Regional-air exchange did not reconcile vapor and cloud balances along the eastern boundary."
}

$scour = Join-Path $run "erodible-deposits.genesis"
$scourSplit = Join-Path $run "erodible-deposits-split.genesis"
Invoke-Genesis "erodible-deposits.txt" @("new", $scour, "--erodible-deposits", "--ticks", "2400")
Invoke-Genesis "erodible-deposits-split.txt" @("new", $scourSplit, "--erodible-deposits", "--ticks", "2101")
Invoke-Genesis "erodible-deposits-resume.txt" @("resume", $scourSplit, "--ticks", "299")
if ((Get-FileHash -LiteralPath $scour).Hash -ne (Get-FileHash -LiteralPath $scourSplit).Hash -or
    -not (Select-String -LiteralPath (Join-Path $run "erodible-deposits-resume.txt") -Pattern "Flow can scour newly accumulated sediment" -SimpleMatch -Quiet)) {
    throw "Erodible-deposit state did not survive replay."
}

$seeded = Join-Path $run "seeded-terrain.genesis"
$seededSplit = Join-Path $run "seeded-terrain-split.genesis"
$seededModes = @("--seeded-terrain", "--erodible-deposits", "--seed", "17")
Invoke-Genesis "seeded-terrain.txt" (@("new", $seeded, "--ticks", "2400") + $seededModes)
Invoke-Genesis "seeded-terrain-split.txt" (@("new", $seededSplit, "--ticks", "2101") + $seededModes)
Invoke-Genesis "seeded-terrain-resume.txt" @("resume", $seededSplit, "--ticks", "299")
if ((Get-FileHash -LiteralPath $seeded).Hash -ne (Get-FileHash -LiteralPath $seededSplit).Hash -or
    -not (Select-String -LiteralPath (Join-Path $run "seeded-terrain-resume.txt") -Pattern "Seeded terrain | seed 17" -SimpleMatch -Quiet)) {
    throw "Founding terrain did not survive seed and erosion replay."
}

$tributary = Join-Path $run "tributary.genesis"
$tributarySplit = Join-Path $run "tributary-split.genesis"
$tributaryModes = @('--tributary-terrain', '--bank-storage', '--erodible-deposits', '--seed', '17')
Invoke-Genesis "tributary.txt" (@('new', $tributary, '--ticks', '2400') + $tributaryModes)
Invoke-Genesis "tributary-split.txt" (@('new', $tributarySplit, '--ticks', '2101') + $tributaryModes)
Invoke-Genesis "tributary-resume.txt" @('resume', $tributarySplit, '--ticks', '299')
$tributaryCells = @(& $exe inspect $tributary --csv | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or $tributaryCells.Count -ne 2560 -or
    (Get-FileHash -LiteralPath $tributary).Hash -ne (Get-FileHash -LiteralPath $tributarySplit).Hash -or
    -not (Select-String -LiteralPath (Join-Path $run 'tributary-resume.txt') -SimpleMatch 'second headwater valley' -Quiet) -or
    -not (Select-String -LiteralPath (Join-Path $run 'tributary-resume.txt') -SimpleMatch 'exchange across exposed banks' -Quiet)) {
    throw 'Tributary terrain or bank storage did not survive replay.'
}
$headwaters = $tributaryCells | Where-Object { $_.x -eq '0' -and $_.region -eq 'River' } | Measure-Object y -Minimum -Maximum
if ($headwaters.Maximum - $headwaters.Minimum -lt 6) { throw 'The saved terrain is missing its second headwater.' }

$channelWorld = Join-Path $run 'inset-channel.genesis'
$channelSplit = Join-Path $run 'inset-channel-split.genesis'
$channelModes = @('--inset-channels', '--tributary-terrain', '--bank-storage', '--regional-air', '--seasons', '--tides', '--no-life', '--seed', '73')
Invoke-Genesis 'inset-channel.txt' (@('new', $channelWorld, '--ticks', '960') + $channelModes)
Invoke-Genesis 'inset-channel-split.txt' (@('new', $channelSplit, '--ticks', '709') + $channelModes)
Invoke-Genesis 'inset-channel-resume.txt' @('resume', $channelSplit, '--ticks', '251')
$channelHash = (Get-FileHash -LiteralPath $channelWorld).Hash
$channelGrid = @(& $exe inspect $channelWorld --csv | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or $channelGrid.Count -ne 2560 -or
    (Get-FileHash -LiteralPath $channelSplit).Hash -ne $channelHash -or
    -not ($channelGrid | Where-Object {
        $_.inset_channel -eq 'true' -and [double]$_.surface_wetted_fraction -eq 0.1 -and
        [double]$_.surface_depth_m -gt [double]$_.surface_water_equivalent_m
    })) {
    throw 'Inset channel geometry did not survive replay or show different depth and storage.'
}
$channelBudget = @(& $exe inspect $channelWorld --budget | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or $channelBudget.Count -ne 2560 -or
    (Get-FileHash -LiteralPath $channelWorld).Hash -ne $channelHash -or
    ($channelBudget | Where-Object {
        [math]::Abs([double]$_.surface_balance_error_m3) -gt 1e-7 -or
        [math]::Abs([double]$_.surface_balance_error_salt_kg) -gt 1e-6
    })) {
    throw 'Inset channel water or salt budget failed.'
}

$standaloneChannel = Join-Path $run 'inset-channel-standalone.genesis'
Invoke-Genesis 'inset-channel-standalone.txt' @('new', $standaloneChannel, '--ticks', '129', '--inset-channels')
Invoke-Genesis 'inset-channel-standalone-resume.txt' @('resume', $standaloneChannel, '--ticks', '63')
if ((Read-Tick $standaloneChannel) -ne 192) {
    throw 'Inset channels did not resume as the only extended option.'
}

$aquifer = Join-Path $run "unconfined-groundwater.genesis"
$aquiferSplit = Join-Path $run "unconfined-groundwater-split.genesis"
Invoke-Genesis "unconfined-groundwater.txt" @("new", $aquifer, "--unconfined-groundwater", "--ticks", "2400")
Invoke-Genesis "unconfined-groundwater-split.txt" @("new", $aquiferSplit, "--unconfined-groundwater", "--ticks", "2101")
Invoke-Genesis "unconfined-groundwater-resume.txt" @("resume", $aquiferSplit, "--ticks", "299")
$aquiferCells = @(& $exe inspect $aquifer --csv | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or $aquiferCells.Count -ne 2560 -or
    (Get-FileHash -LiteralPath $aquifer).Hash -ne (Get-FileHash -LiteralPath $aquiferSplit).Hash -or
    $aquiferCells[0].PSObject.Properties.Name -notcontains 'horizontal_conductivity_ratio' -or
    ($aquiferCells | Where-Object {
        [double]$_.saturated_ground_depth_m -lt 0 -or [double]$_.saturated_ground_depth_m -gt 10 -or
        [double]$_.horizontal_conductivity_ratio -le 0
    })) {
    throw "Unconfined groundwater state or diagnostics failed verification."
}

$variableAquifer = Join-Path $run 'variable-aquifer.genesis'
$variableSplit = Join-Path $run 'variable-aquifer-split.genesis'
$variableModes = @('--estuary-terrain', '--density-groundwater', '--seeded-aquifer', '--tides', '--bank-storage', '--seed', '17')
Invoke-Genesis 'variable-aquifer.txt' (@('new', $variableAquifer, '--ticks', '2400') + $variableModes)
Invoke-Genesis 'variable-aquifer-split.txt' (@('new', $variableSplit, '--ticks', '2101') + $variableModes)
Invoke-Genesis 'variable-aquifer-resume.txt' @('resume', $variableSplit, '--ticks', '299')
$variableCells = @(& $exe inspect $variableAquifer --csv | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or $variableCells.Count -ne 2560 -or
    (Get-FileHash -LiteralPath $variableAquifer).Hash -ne (Get-FileHash -LiteralPath $variableSplit).Hash -or
    ($variableCells | Where-Object {
        [double]$_.aquifer_thickness_m -lt 4 -or [double]$_.aquifer_thickness_m -gt 16 -or
        [double]$_.saturated_ground_depth_m -gt [double]$_.aquifer_thickness_m + 1e-8 -or
        [math]::Abs([double]$_.elevation_m - [double]$_.aquifer_base_m - [double]$_.aquifer_thickness_m) -gt 1e-6
    })) {
    throw 'The variable aquifer geometry or replay failed verification.'
}
$extent = $variableCells | Measure-Object aquifer_thickness_m -Minimum -Maximum
if ($extent.Maximum - $extent.Minimum -lt 2 -or
    -not (Select-String -LiteralPath (Join-Path $run 'variable-aquifer-resume.txt') -SimpleMatch 'responds to salinity' -Quiet)) {
    throw 'The checkpoint failed to retain aquifer variation or the density rule.'
}

$bank = Join-Path $run "bank-seepage.genesis"
$bankSplit = Join-Path $run "bank-seepage-split.genesis"
Invoke-Genesis "bank-seepage.txt" @("new", $bank, "--bank-seepage", "--ticks", "2400")
Invoke-Genesis "bank-seepage-split.txt" @("new", $bankSplit, "--bank-seepage", "--ticks", "2101")
Invoke-Genesis "bank-seepage-resume.txt" @("resume", $bankSplit, "--ticks", "299")
if ((Get-FileHash -LiteralPath $bank).Hash -ne (Get-FileHash -LiteralPath $bankSplit).Hash) {
    throw "Bank seepage state did not survive replay."
}
$bankBudget = @(& $exe inspect $bank --budget | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or $bankBudget.Count -ne 2560 -or
    $bankBudget[0].PSObject.Properties.Name -notcontains 'bank_seepage_in_m3') {
    throw "Bank seepage budget is incomplete."
}
$bankIn = ($bankBudget | Measure-Object bank_seepage_in_m3 -Sum).Sum
$bankOut = ($bankBudget | Measure-Object bank_seepage_out_m3 -Sum).Sum
if ($bankIn -le 0 -or [math]::Abs($bankIn - $bankOut) -gt 1e-6) {
    throw "Bank seepage did not reconcile between the ground and surface."
}

$storage = Join-Path $run "bank-storage.genesis"
$storageSplit = Join-Path $run "bank-storage-split.genesis"
$storageModes = $seededModes + @("--bank-storage", "--root-stability", "--tides", "--karst", "--seasons", "--nutrients")
Invoke-Genesis "bank-storage.txt" (@("new", $storage, "--ticks", "2400") + $storageModes)
Invoke-Genesis "bank-storage-split.txt" (@("new", $storageSplit, "--ticks", "2101") + $storageModes)
Invoke-Genesis "bank-storage-resume.txt" @("resume", $storageSplit, "--ticks", "299")
if ((Get-FileHash -LiteralPath $storage).Hash -ne (Get-FileHash -LiteralPath $storageSplit).Hash) {
    throw "Bank storage state did not survive replay."
}
$storageBudget = @(& $exe inspect $storage --budget | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or $storageBudget.Count -ne 2560) {
    throw "Bank storage budget is incomplete."
}
foreach ($quantity in @('m3', 'salt_kg', 'nutrient_kg')) {
    $recharge = ($storageBudget | Measure-Object "bank_storage_in_$quantity" -Sum).Sum
    $loss = ($storageBudget | Measure-Object "bank_storage_out_$quantity" -Sum).Sum
    if ($recharge -le 0 -or [math]::Abs($recharge - $loss) -gt 1e-6) {
        throw "Bank storage did not reconcile for $quantity."
    }
}

$storageHash = (Get-FileHash -LiteralPath $storage).Hash
$bankCells = @(& $exe inspect $storage --bank-series 1 | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or $bankCells.Count -eq 0 -or
    (Get-FileHash -LiteralPath $storage).Hash -ne $storageHash) {
    throw "Bank series produced no active cells or changed its checkpoint."
}
$bankColumns = @('bank_seepage_in', 'bank_seepage_out', 'bank_storage_in', 'bank_storage_out')
$activeBudgetCells = @{}
foreach ($cell in $storageBudget) {
    foreach ($column in $bankColumns) {
        if ([double]$cell.(${column} + '_m3') -gt 0) {
            $activeBudgetCells["$($cell.x),$($cell.y)"] = $cell
            break
        }
    }
}
foreach ($cell in $bankCells) {
    $key = "$($cell.x),$($cell.y)"
    $expected = $activeBudgetCells[$key]
    if ($null -eq $expected -or $cell.start_tick -ne '2400' -or $cell.end_tick -ne '2496' -or
        $cell.region -ne $expected.region) {
        throw "Unexpected bank series row at $key."
    }
    foreach ($column in $bankColumns) {
        foreach ($unit in @('m3', 'salt_kg')) {
            $property = "${column}_$unit"
            if ($cell.$property -ne $expected.$property) {
                throw "Bank series disagrees with the cell budget at $key for $property."
            }
        }
    }
    $activeBudgetCells.Remove($key)
}
if ($activeBudgetCells.Count -ne 0) { throw "Bank series omitted active cells." }

$series = @(& $exe inspect $storage --water-series 2 | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or $series.Count -ne 8 -or
    (Get-FileHash -LiteralPath $storage).Hash -ne $storageHash -or
    ($series | Where-Object { [int]$_.end_tick -ne ([int]$_.start_tick + 96) }) -or
    @($series | Where-Object { $_.start_tick -eq '2496' }).Count -ne 4) {
    throw "Water series did not cover two consecutive days or changed its checkpoint."
}
$columns = [ordered]@{
    rain_m3 = 'rain_m3'
    surface_water_m3 = 'surface_final_m3'
    surface_salt_kg = 'surface_final_salt_kg'
    bank_seepage_in_m3 = 'bank_seepage_in_m3'
    bank_storage_in_m3 = 'bank_storage_in_m3'
    bank_storage_out_salt_kg = 'bank_storage_out_salt_kg'
}
foreach ($row in @($series | Where-Object { $_.start_tick -eq '2400' })) {
    $cells = @($storageBudget | Where-Object { $_.region -eq $row.region })
    if ($cells.Count -ne [int]$row.cells) { throw "Water series region cell count differs." }
    foreach ($column in $columns.GetEnumerator()) {
        $expected = ($cells | Measure-Object $column.Value -Sum).Sum
        $difference = [math]::Abs([double]$row.($column.Key) - $expected)
        if ($difference -gt 1e-10 * [math]::Max(1.0, [math]::Abs($expected))) {
            throw "Water series disagrees with the cell budgets for $($row.region) $($column.Key)."
        }
    }
}

$localSeries = @(& $exe inspect $storage --water-series 1 0 17 5 23 | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or ($localSeries | Measure-Object cells -Sum).Sum -ne 42 -or
    (Get-FileHash -LiteralPath $storage).Hash -ne $storageHash) {
    throw 'The local water series did not include the entire rectangle or modified its source.'
}
foreach ($row in $localSeries) {
    $selected = @($storageBudget | Where-Object {
        $_.region -eq $row.region -and [int]$_.x -le 5 -and [int]$_.y -ge 17 -and [int]$_.y -le 23
    })
    if ([int]$row.cells -ne $selected.Count -or $row.start_tick -ne '2400' -or $row.end_tick -ne '2496') {
        throw "Unexpected cells or ticks for the local $($row.region) water series."
    }
    foreach ($column in $columns.GetEnumerator()) {
        $expected = ($selected | Measure-Object $column.Value -Sum).Sum
        if ([math]::Abs([double]$row.($column.Key) - $expected) -gt 1e-10 * [math]::Max(1.0, [math]::Abs($expected))) {
            throw "Local water series disagrees with the $($row.region) $($column.Key) budget."
        }
    }
}

$seriesEnd = Join-Path $run "water-series-end.genesis"
Invoke-Genesis "water-series-fork.txt" @("fork", $storage, $seriesEnd)
Invoke-Genesis "water-series-end.txt" @("resume", $seriesEnd, "--ticks", "192")
$replayed = @(& $exe inspect $seriesEnd --csv | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or $replayed.Count -ne 2560) {
    throw "Could not inspect the final water series tick."
}
foreach ($row in @($series | Where-Object { $_.start_tick -eq '2496' })) {
    $cells = @($replayed | Where-Object { $_.region -eq $row.region })
    $head = ($cells | Measure-Object ground_head_m -Average).Average
    $wet = @($cells | Where-Object { [double]$_.surface_depth_m -ge 0.015 }).Count
    if ($cells[0].tick -ne '2592' -or $wet -ne [int]$row.wet_cells -or
        [math]::Abs([double]$row.mean_ground_head_m - $head) -gt 1e-8) {
        throw "Water series disagrees with the end-of-day snapshot for $($row.region)."
    }
}

foreach ($direction in @('east', 'south')) {
    $wholeSection = @(& $exe inspect $storage --flow-series 2 $direction 20 16 24 | ConvertFrom-Csv)
    if ($LASTEXITCODE -ne 0) { throw "Could not measure the $direction section." }
    $firstSection = @(& $exe inspect $storage --flow-series 2 $direction 20 16 20 | ConvertFrom-Csv)
    if ($LASTEXITCODE -ne 0) { throw "Could not measure the first $direction span." }
    $secondSection = @(& $exe inspect $storage --flow-series 2 $direction 20 21 24 | ConvertFrom-Csv)
    if ($LASTEXITCODE -ne 0 -or $wholeSection.Count -ne 2 -or $firstSection.Count -ne 2 -or $secondSection.Count -ne 2) {
        throw "Incomplete $direction section series."
    }
    for ($day = 0; $day -lt 2; $day++) {
        $row = $wholeSection[$day]
        if ($row.direction -ne $direction -or [int]$row.start_tick -ne (2400 + 96 * $day) -or
            [int]$row.end_tick -ne (2496 + 96 * $day) -or
            [math]::Abs([double]$row.net_m3 - ([double]$row.forward_m3 - [double]$row.reverse_m3)) -gt 1e-5 -or
            [math]::Abs([double]$row.mean_net_m3_s - [double]$row.net_m3 / 86400) -gt 1e-8) {
            throw "Invalid daily flow or discharge in $direction."
        }
        foreach ($column in @('forward_m3', 'reverse_m3', 'forward_advected_salt_kg', 'reverse_advected_salt_kg')) {
            $total = [double]$row.$column
            $parts = [double]$firstSection[$day].$column + [double]$secondSection[$day].$column
            if ($total -lt 0 -or [math]::Abs($total - $parts) -gt 1e-10 * [math]::Max(1.0, $total)) {
                throw "The $direction section did not equal the sum of its spans for $column."
            }
        }
    }
}
if ((Get-FileHash -LiteralPath $storage).Hash -ne $storageHash) { throw "Flow series changed its source checkpoint." }

$stationRows = @(& $exe inspect $storage --cell-series 192 70 63 20 48 20 | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or $stationRows.Count -ne 8 -or
    (($stationRows | Select-Object -ExpandProperty tick -Unique) -join ',') -ne '2400,2470,2540,2592' -or
    (Get-FileHash -LiteralPath $storage).Hash -ne $storageHash) {
    throw 'Cell series did not include each station and the exact final tick, or changed its source save.'
}
foreach ($station in @($stationRows | Where-Object tick -eq '2592')) {
    $cell = $replayed | Where-Object { $_.x -eq $station.x -and $_.y -eq $station.y }
    if (-not $cell -or -not $station.offshore_head_m -or
        [math]::Abs([double]$station.surface_depth_m - [double]$cell.surface_depth_m) -gt 1e-8 -or
        [math]::Abs([double]$station.ground_head_m - [double]$cell.ground_head_m) -gt 1e-8 -or
        [math]::Abs([double]$station.surface_salinity_kg_m3 - [double]$cell.surface_salinity_kg_m3) -gt 1e-8) {
        throw 'The cell series did not match the resumed checkpoint.'
    }
}

$pathWorld = Join-Path $run 'wet-path-founding.genesis'
Invoke-Genesis 'wet-path-founding.txt' @('new', $pathWorld, '--ticks', '0')
$pathHash = (Get-FileHash -LiteralPath $pathWorld).Hash
$pathRows = @(& $exe inspect $pathWorld --wet-path-series 8 3 0 20 63 20 | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or $pathRows.Count -ne 4 -or ($pathRows.tick -join ',') -ne '0,3,6,8' -or
    $pathRows[0].wet_connected -ne 'true' -or $pathRows[0].fresh_connected -ne 'false' -or
    [int]$pathRows[0].fresh_reachable_cells -ge [int]$pathRows[0].wet_reachable_cells -or
    (Get-FileHash -LiteralPath $pathWorld).Hash -ne $pathHash) {
    throw 'Wet-path sampling did not retain the save or detect the founding marine boundary.'
}

$freshRoute = @(& $exe inspect $pathWorld --fresh-route 0 20 24 20 | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or $freshRoute.Count -lt 25 -or
    "$($freshRoute[0].x),$($freshRoute[0].y)" -ne '0,20' -or
    "$($freshRoute[-1].x),$($freshRoute[-1].y)" -ne '24,20') {
    throw 'Fresh route did not connect the founding river to the lake.'
}
$minDepth = ($freshRoute | Measure-Object surface_depth_m -Minimum).Minimum
if (-not ($freshRoute | Where-Object shallowest -eq 'true')) {
    throw 'Freshwater route did not mark a shallowest cell.'
}
for ($i = 0; $i -lt $freshRoute.Count; $i++) {
    $cell = $freshRoute[$i]
    if ($cell.tick -ne '0' -or [int]$cell.step -ne $i -or
        $cell.meets_wet_threshold -ne 'true' -or [double]$cell.surface_salinity_kg_m3 -ge 0.5 -or
        ($cell.shallowest -eq 'true' -and [double]$cell.surface_depth_m -ne $minDepth)) {
        throw "Unexpected freshwater route data at step $i."
    }
    if ($i -gt 0) {
        $prior = $freshRoute[$i - 1]
        $distance = [math]::Abs([int]$cell.x - [int]$prior.x) + [math]::Abs([int]$cell.y - [int]$prior.y)
        if ($distance -ne 1) { throw "Freshwater route crossed a nonadjacent cell at step $i." }
    }
}
$blockedRoute = @(& $exe inspect $pathWorld --fresh-route 0 20 63 20 | ConvertFrom-Csv)
if ($LASTEXITCODE -ne 0 -or $blockedRoute.Count -ne 0 -or
    (Get-FileHash -LiteralPath $pathWorld).Hash -ne $pathHash) {
    throw 'Freshwater route crossed the marine boundary or changed its source save.'
}

Write-Host "Verified watershed and chemical budgets, water, flow, cell, wet-path and bank series, freshwater routes, inset channels, variable and density-dependent groundwater, bank seepage and storage, seeded terrain and tributary replay, deposit scour, fault state, lava routing, seasonal heat and ice, vegetation controls, winds, cloud radiation, finite rain evaporation, regional-air exchange, checkpoint and worker recovery, and clean background pause."

