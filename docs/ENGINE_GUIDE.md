# Genesis Engine guide

This guide follows the source in this checkout. For the packaged Windows engine, see the [Windows quick start](../WINDOWS_QUICKSTART.md). The [world simulation roadmap](../WORLD_DYNAMICS.md) tracks modeled processes and remaining work.

- [Native viewer](#native-viewer-prototype)
- [Windows build and CPU profiles](#try-the-watershed-on-windows)
- [What a tick does](#what-a-tick-does)
- [Experimental models](#experimental-models)
- [Checkpoints and inspection](#checkpoints-and-inspection)
- [Windows benchmark](#benchmark-on-the-project-pc)
- [Model boundaries](#model-boundaries)

## Desktop game direction

The game will run in its own desktop application, starting with Windows. The HTML checkpoint report is a development tool for inspecting simulation data. The first graphical milestone is one watershed in an original stylized 3D scene with sculpted terrain, visible river and coastal water, day and night lighting, and a camera that can move from the whole watershed down to individual habitats. A cutaway can expose the cave and groundwater without obscuring the surface scene.

For the final art direction, aim for richer 3D materials, lighting and geometry that stay readable at habitat scale as well as from above.

The renderer prototype is a separate native client built with Bevy and `wgpu`. The Rust simulation remains headless. The simulation worker owns its ticks and saves independently of the desktop window.

### Native viewer prototype

On Windows with Rust and a linker installed, build the headless engine first so the viewer can create or resume a world. The first viewer build downloads its dependencies.

```powershell
cargo build --release --locked --offline
cargo build --manifest-path viewer/Cargo.toml --locked --jobs 3
.\viewer\target\debug\genesis-viewer.exe
.\viewer\target\debug\genesis-viewer.exe runs\first.genesis
```

Starting without a checkpoint opens the most recently saved desktop world, or shows the founding watershed if there are no readable local saves. Pass a checkpoint path or drop a `.genesis` checkpoint into the window to follow a different world. The viewer keeps the last readable snapshot if opening or refreshing fails. Use `--static` to hold the currently opened save. The viewer opens checkpoints read-only and leaves any simulation worker running when it closes.

Choose **New reference world** for the basic watershed, water cycle, and aquatic population. **New evolving world** starts the same founding watershed with the experimental terrain, rooted slopes, atmosphere, seasons, thermal vapor drift, ice, CO₂ heat feedback, tides, cave chemistry, faults, and lava models active. Land color reflects live vegetation cover where the save tracks it. Both presets use the default engine seed. Geological events still depend on local conditions.

The evolving preset reproduced a byte-identical checkpoint at day 400 after a pause. The sampled lake center remained 6.57 m deep and fresh, and the coastal sample remained near 33.09 kg/m³ salinity. The upstream river sample at cell (5, 20) fell to about 3 mm, below the 15 mm threshold for the wet map and viewer. Long-duration upstream water supply remains a validation target for the coupled models.

At the same day and cell, an otherwise identical fixed-wind run held 52 mm. Over the following day it received 2.47 mm of rain and lost 2.75 mm to evaporation. The thermal-wind run received zero rain and lost 10.02 mm to evaporation. A separate thermal-wind run with the canopy and its slope-reinforcement coupling disabled held 3.1 mm at day 400. These are local comparisons over one simulated day. Seasonal and spatial checks remain part of river validation.

Use **Pause** to request a save and stop, or **Resume** to continue the selected world from its latest save with its original processes. New worlds go in `%LOCALAPPDATA%\Genesis\Worlds` on Windows. Use `--world-dir <path>` to choose where the app creates them. The viewer looks for the worker alongside its executable or in the engine's release build folder. Use `--engine <path>` to point to a different worker executable. Desktop-launched workers publish saves every five seconds and keep their logs beside the checkpoint.

Click terrain or water to inspect its elevation, depth, salinity, water table, and local population. The panel also shows available canopy, ice, inset channel width and wetted area. Drag with the left mouse button to orbit, right-drag to pan, or scroll to zoom. Press **C** to open the cave cutaway, **L** for organism markers, **T** for the saved daylight level, or **R** to reset the camera. Elevation is exaggerated for readability. The terrain and water shapes come from the loaded world, while the lighting and colors are presentation choices.

The viewer shades land with surface texture and visible strata along exposed edges. In worlds that track vegetation, local canopy cover controls the distribution of stylized tree geometry. Water clips against the terrain and has animated ripples. Interpolated shoreline depth adds a shallow-water gradient and subtle foam, stronger along saltwater banks. Salinity, depth and suspended sediment affect the water color. Ice from the optional freezing model fades out ripples and lightens the surface. These details are rendered from the snapshot without advancing the simulation.

Use `--screenshot preview.bmp` with a checkpoint path to capture the opening view into a new file and close the viewer. Use `--static` to hold that snapshot for the capture.

Found a world with **--observe-precipitation** to save the rain and snow that reached the ground from upper air in the last completed tick. Combine it with **--finite-snow-flight** to observe the falling-snow model. Open the save in the viewer and press **P**, or launch with **--precipitation**, to show the precipitation layer. Click a cell to see the amounts in millimetres of water equivalent. The values come from the saved simulation tick. The snapshot CSV includes the same observations in metres of water equivalent.

The viewer uses automatic graphics adapter selection. Pass `--vulkan` or `--dx12` to exercise a specific graphics API. The renderer logs its active adapter at startup. Hardware support depends on the OS, graphics API and driver. There is no vendor check in the viewer or CPU simulation.

The Windows verification script exercises both backends by default. It checks that each viewer reopens the latest local world and advances with the worker's saves, then checks that the worker keeps running after the window closes. Use `-Backend vulkan` or `-Backend dx12` to exercise one backend. Both passed on the RX 9060 XT. Other machines still need runtime testing.

```powershell
.\viewer\scripts\verify-windows.ps1
```

The Genesis code is MIT licensed. [Bevy is dual-licensed under MIT or Apache 2.0](https://bevy.org/learn/quick-start/introduction/). A distributed viewer binary needs the applicable notices for the dependencies included in that build.

## Try the watershed on Windows

If you have the Windows ZIP, use the [binary quick start](../WINDOWS_QUICKSTART.md). The steps below build the executable from source.

From the repository root, use PowerShell with Rust 1.89 or newer and a linker for your Rust toolchain. The project has no external Rust crates. This demo writes a checkpoint after 125 simulated days, shows the watershed and its evolving population, then advances the same world by one more day.

For Rust GNU with MSYS2 UCRT64, use `./scripts/build-windows.ps1` in place of the first line below. It adds the UCRT64 directory to the build's `PATH` so the linker can load `libgcc_s_seh-1.dll` and `libwinpthread-1.dll`.

```powershell
cargo build --release --locked --offline
New-Item -ItemType Directory -Force runs | Out-Null
$world = Join-Path $PWD ('runs\demo-{0}.genesis' -f [guid]::NewGuid().ToString('N'))
$engine = '.\target\release\genesis-engine.exe'
& $engine new $world --seed 42 --ticks 12000
& $engine inspect $world --map
& $engine inspect $world --map life
& $engine resume $world --ticks 96
```

Run the test suite and lint checks with `cargo test --release --locked --offline` and `cargo clippy --all-targets --locked --offline -- -D warnings`. The Windows build script can also use a Rust GNU toolchain installed in the workspace. Use **-GnuBin** if MSYS2 is installed outside the default location and its UCRT64 **bin** directory is missing from your PATH.

```powershell
.\scripts\build-windows.ps1
.\scripts\build-windows.ps1 -Action test
.\scripts\build-windows.ps1 -Action clippy
```

Start a bounded demonstration and inspect it from the engine folder.

```powershell
New-Item -ItemType Directory -Force runs | Out-Null
$engine = '.\target\release\genesis-engine.exe'
& $engine new runs\first.genesis --seed 42 --ticks 12000
& $engine inspect runs\first.genesis --map
& $engine inspect runs\first.genesis --map salt
& $engine inspect runs\first.genesis --map cave
& $engine inspect runs\first.genesis --map life
& $engine inspect runs\first.genesis --csv | Set-Content runs\first.csv
& $engine inspect runs\first.genesis --budget | Set-Content runs\first-water-budget.csv
& $engine resume runs\first.genesis --ticks 12000
```

Omit **--ticks** to run continuously. A started run saves every 30 wall-clock seconds by default and on graceful pause. Ctrl+C pauses a foreground run. For a hidden worker, use a separate PowerShell window to inspect it or request a pause.

```powershell
$world = Join-Path $PWD 'runs\background.genesis'
$exe = (Resolve-Path '.\target\release\genesis-engine.exe').Path
Start-Process -FilePath $exe -ArgumentList ('new "{0}" --save-secs 10' -f $world) -WindowStyle Hidden -RedirectStandardOutput "$world.log" -RedirectStandardError "$world.err.log"
# Once the checkpoint appears
& $exe inspect $world --map
& $exe pause $world
```

Wait for **paused by request** in the log before resuming. Use **resume** in the background command for an existing world. The process consumes the pause file after it saves. Use **--rate 96** for at most one simulated day per wall-clock second or omit it for the highest throughput the host budget allows. The first saved snapshot appears as the worker starts. Run **& $exe watch $world** from another PowerShell window to follow saved ticks. Add a map layer such as **terrain**, **plants**, **heat**, or **ice** to display it with each new snapshot. Ctrl+C closes the watcher while the hidden worker continues.

The runner uses below-normal process priority, a Windows Job Object hard CPU cap, and measured duty-cycle pacing. Busy defaults to 10% of total CPU and Idle defaults to 50%. When Windows rejects Job Object assignment, the runner reports the error and uses measured pacing. The default 1,536 MiB budget is checked at tick boundaries against the larger of the process's working set and private committed bytes. The runner saves and exits on reaching that budget. Use **resume** with a suitable budget to continue. A sudden shutdown can lose progress since the last completed save. [Microsoft Job Object CPU rate control](https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-jobobject_cpu_rate_control_information) · [Microsoft working set documentation](https://learn.microsoft.com/en-us/windows/win32/memory/working-set)

### CPU profiles

Use these commands from another PowerShell window while the worker is running. The setting is stored beside the checkpoint and persists across restarts.

```powershell
& $exe cpu $world busy
& $exe cpu $world idle
& $exe cpu $world auto
```

Busy is the startup default. Select it before a game, encode, or other intensive work. Idle selects the higher CPU limit immediately. Auto allows Idle after five minutes without interactive input and while other CPU use is low. It selects Busy when input resumes or external CPU load reaches 25%, and allows Idle again once that load drops below 15%. Start a worker with **--auto-idle-secs 300** to opt into Auto on a checkpoint with no saved mode. Use **--cpu-percent 10 --idle-cpu-percent 65** to set the two limits for that run.

Auto reads input inactivity in the worker's Windows session and samples overall Windows CPU time every two seconds, excluding Genesis itself. Manual Busy is available for intensive work you want to prioritize. The prototype's tick currently runs on one thread, which can use roughly one of the i5-10400's 12 logical processors even with a 50% or higher ceiling. The selected mode affects throughput without changing tick order, duration, or checkpoint state. [Microsoft Windows input idle detection](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getlastinputinfo) · [Microsoft system CPU time](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-getsystemtimes)

## What a tick does

1. The daily light curve sets a local evaporation and condensation balance with an elevation-dependent vapor capacity. Evaporation carries water into the vapor store and leaves salt in the liquid or on a dried cell. Oversaturated vapor condenses into surface water.
2. Surface water and groundwater exchange across the permeable bed. The difference in local hydraulic head determines the direction and permeability scales the rate. Below the land surface, unconfined storage uses a specific yield. Above saturation, a separate pressure-storage coefficient sets the head. [USGS groundwater hydraulics](https://water.usgs.gov/ogw/pubs/TWRI3-B2/TWRI3-B2-with-links.pdf)
3. A shared snapshot determines runoff, groundwater flow, wind-driven vapor transport, cave recharge and spring discharge. The cave has a floor, roof, free surface and a pressurized storage regime. The final cave node connects through a buried conduit to a lower river reach. Adjacent liquid stores carry dissolved salt with the water and mix salt along concentration gradients. In this closed domain, both water volume and salt mass can be reconciled against their founding inventories.
4. If seeded with life, abstract aquatic organisms occupy at most one spot per wet surface cell. They gain energy from light, pay maintenance and movement costs, and lose energy under salinity stress. Reproduction transfers energy into an offspring that inherits three scalar traits and may mutate one of them. Traits affect salinity preference, light-energy uptake and motility. **--no-life** starts a physical control run. The seed controls founder traits and ecological random draws. Every founding seed uses the same terrain and water inventory.

The founding planet uses a mass of 0.63 Earth masses and a radius of 0.85 Earth radii. The engine derives 8.563 m/s² from Newtonian surface gravity and uses it in gravity-driven transport. The tick ledger reports gross cumulative transfers by process, so repeatedly moved water and salt can register more than once. Stored volumes use water depth equivalents over the full cell area. Cave depth is the free-water height within its smaller void.


## Experimental models

### Channel geometry experiment

Found a world with **--inset-channels** to use experimental 10 m wide channels in upstream river cells with column indices 0–29. Above 0.5 m of channel depth, the water covers the full cell. Adjacent inset cells exchange runoff through a frictional opening. Water flowing from a channel into a hillside cell must first reach the bank crest. Evaporation and vertical soil exchange use the surface footprint, and bank exchange uses the hydraulic head. The mode keeps water and dissolved mass in water-equivalent stores across the full cell, so a narrower channel can be deeper with the same inventory.

```powershell
& $engine new runs\inset-73.genesis --inset-channels --tributary-terrain --bank-storage --seasons --seed 73 --ticks 4800
& $engine inspect runs\inset-73.genesis --csv | Set-Content runs\inset-cells.csv
```

The checkpoint remembers the mode and requires a build that understands it. CSV inspection adds `surface_water_equivalent_m`, `surface_wetted_fraction` and `inset_channel`. The usual depth column and wet-path thresholds use hydraulic depth. Budget volumes continue to use water-equivalent storage. The viewer uses the depth while drawing at cell resolution.

Channel dimensions and friction are provisional. Use **--shared-channel-flow** with `new` or `bench` to enable inset geometry and share supply and receiving capacity across connected inset faces. The solver uses current bed elevations, so erosion or deposition can change the reaches that pass water during a tick. It hands the bounded volumes to the same material transport as the rest of the map. Banks, runoff outside the inset reach and other water stores can also change final stages. The checkpoint records the new setting and requires a reader that supports it.

Use **--channel-width-m N** with `new` or `bench` to change the upstream inset width in whole metres from 1 to 100. The option enables inset channels and sets both the storage width and the opening between inset cells. The 0.5 m bankfull depth still applies. The default width is 10 m, and giving 10 explicitly preserves the standard checkpoint format. Other widths are recorded in the save and require a reader that supports them.

```powershell
& $engine new runs\shared-73.genesis --shared-channel-flow --tributary-terrain --regional-air --bank-storage --seasons --tides --no-life --seed 73 --ticks 4800
```

In a seed-73 test year, the shared mode kept a qualifying freshwater connection to the lake at 99 daily samples compared with 96 under the earlier inset setting. The outlet first sampled dry on day 140 in both runs.

In a follow-up with shared flow and the same founding water and salt, the 5 m, 10 m, and 25 m widths kept a qualifying path at 108, 99, and 84 daily samples respectively. The outlet first sampled dry on day 141 in the 5 m case and day 140 in the other cases. A wider or narrower channel changes the runoff response while groundwater supply still controls the end of the dry-down.

### Optional evolving terrain

Found a world with **--geomorphology** to enable erosion, suspended sediment transport and deposition. Water shear and local sediment availability control erosion. Settling raises the bed, which changes the hydraulic head and future runoff. The default model uses one sediment class over fixed rock.

Use **--graded-sediment** to track two mobile grain classes. The coarser fraction takes stronger flow to entrain and settles faster when flow weakens. Both fractions have separate bed and suspended inventories, travel with runoff, and contribute to bed elevation. A landslide moves both classes in the local proportions. The CSV reports both inventories and their totals. Settling and entrainment coefficients are provisional, and bedload and sorting with depth remain open. [USGS particle settling observations](https://www.usgs.gov/publications/estimating-settling-velocity-bioclastic-sediment-using-common-grain-size-analysis)

Use **--seeded-terrain** with **--seed** to vary the founding layout. The seed controls river bends, valley width, lake-floor elevation, permeability and coastal depth. The lake outlet, spring and coastal boundary anchor the prototype geometry. The checkpoint stores the terrain seed separately from the evolving simulation random state.

```powershell
& $engine new runs\seed-17.genesis --seeded-terrain --seed 17 --erodible-deposits --ticks 12000
& $engine inspect runs\seed-17.genesis --basins
```

Use **--tributary-terrain** for a second seeded drainage layout. A separate northern headwater valley joins the main river upstream of the freshwater lake. Its grade, width, confluence and permeability vary with `--seed`. Both valleys start with freshwater and share the downstream lake and coast. The save retains the layout on resume.

```powershell
& $engine new runs\tributary-17.genesis --tributary-terrain --bank-storage --seed 17 --ticks 12000
& $engine inspect runs\tributary-17.genesis --map water
```

The founding connectivity check passed for seeds 0–15. The seed-0 and seed-17 trials put the lowest lake cell at (24, 18) and (24, 22), with different founding capacities of about 1.93 million and 1.69 million m³. Both ran for 125 simulated days with tides, cave chemistry, vegetation and erosion. Seed 17 replayed byte-for-byte after resume.

Use **--estuary-terrain** for a seeded saltwater inlet that extends inland from the eastern shelf. Its head, width and bend vary with the seed. The lake starts fresh, and the upstream spring still feeds the river. The inlet can be combined with `--tributary-terrain`. Add `--tides` to study how site conditions change as sea level rises and falls.

Use **--unconfined-groundwater** to make lateral groundwater flow depend on the thickness of the saturated material shared by adjacent cells. The face uses the mean saturated thickness across the overlap and the harmonic mean of the local conductivity ratios. A dry cell can receive water through a connected face. Lateral groundwater and solute exchange stop where the aquifer intervals fail to overlap. This prototype uses a single 10 m interval beneath each cell and takes lateral conductivity from the existing permeability proxy. [USGS interblock transmissivity study](https://pubs.usgs.gov/publication/wri924124)

Use **--density-groundwater** to include the effect of salinity on pressure along lateral aquifer faces. Water at the same level can move from the saltier column toward the fresher one. A sufficiently higher freshwater level reverses that flow. The model uses a bounded linear density estimate and one mixed groundwater store per cell. Vertical stratification, viscosity and density effects on exchange through beds or banks remain future work. [USGS variable-density groundwater flow](https://pubs.usgs.gov/tm/tm6a22/)

Use **--seeded-aquifer** to vary the thickness of that store from 4 to 16 m under the terrain. The same initial water levels then correspond to different volumes of stored water. Adjacent columns exchange water where their saturated intervals permit it. The CSV includes aquifer thickness and base elevation. This layout treats thickness as a property of the local terrain column. Evolving bedrock and sediment layers remain separate work.

```powershell
& $engine new runs\aquifer-17.genesis --seeded-terrain --seed 17 --unconfined-groundwater --ticks 12000
& $engine inspect runs\aquifer-17.genesis --csv
```

The cell CSV adds `saturated_ground_depth_m` and `horizontal_conductivity_ratio` in this mode. The ratio is relative to the reference permeability coefficient of 0.0004 per tick.

In the seed-17 day-125 trial with tides, cave chemistry, vegetation and erosion, the new rule left 43.72 million m³ in the watershed groundwater cells. The fixed-conductance reference held 45.12 million m³. The largest per-cell residual in the next day's groundwater budget was about 1.7 × 10⁻¹⁰ m³. The split and uninterrupted checkpoints matched byte-for-byte.

In the separate seed-42 regional-air experiment at day 400, upstream cell (5, 20) held 0.361 m of groundwater equivalent with this rule. The water table was still 8.43 m below the riverbed, and the cell had no surface water, rain or seepage on the sampled day.

**--bank-seepage** enables unconfined groundwater and adds discharge into lower neighboring surface cells. Flow requires a saturated opening between the bank and channel and an aquifer head above the receiving water level. The exposed thickness and donor conductivity control the rate. These links discharge in one direction. Vertical infiltration and seepage still use the existing surface–groundwater exchange. [USGS head-dependent drains](https://pubs.usgs.gov/tm/06A35/pdf/TM6-A35.pdf)

```powershell
& $engine new runs\seeping-banks.genesis --bank-seepage --seeded-terrain --seed 17 --ticks 12000
& $engine inspect runs\seeping-banks.genesis --budget
```

The daily budget adds bank-seepage input and output columns for water, salt and enabled nutrients. Those transfers are already included in the surface and groundwater routing balances.

**--bank-storage** enables exchange in both directions. High water can enter a bank through its submerged face and raise the local groundwater head. When the channel level falls far enough, groundwater can flow back. The daily budget records recharge separately from bank seepage and includes the dissolved salt and enabled nutrients carried in each direction. The model uses one groundwater store per cell. Recession rates still need validation across different watersheds. [USGS river and aquifer interaction](https://pubs.usgs.gov/circ/circ1139/htdocs/natural_processes_of_ground.htm)

```powershell
& $engine new runs\bank-storage.genesis --bank-storage --seeded-terrain --seed 17 --ticks 12000
& $engine inspect runs\bank-storage.genesis --budget
```

Use **--water-series DAYS** to replay consecutive simulated days from a saved checkpoint and compare rain, groundwater head, wet cells, surface water and salt, and bank transfers grouped by terrain region. The report streams daily CSV rows. Groundwater heads and wet cells are measured at the end of each day. A cell counts as wet at a surface-water depth of 15 mm or more. The replay uses the background CPU target and leaves the source checkpoint intact. Use `--budget` for a cell-by-cell view.

Append **MIN_X MIN_Y MAX_X MAX_Y** to report only cells in an inclusive rectangle. The simulation still exchanges water with the surrounding map. The same columns report per-region totals for the selected cells, and each transfer is attributed to the cells that sent or received it.

Use **--bank-series DAYS** to locate bank exchange in a checkpoint with bank seepage or storage enabled. Each row describes a cell with a nonzero transfer during that day. It includes the day's water and salt transfers and the end-of-day bed elevation, surface depth and groundwater head. Seepage enters the receiving surface cell and leaves the supplying aquifer cell. Storage leaves the supplying surface cell and enters the receiving bank aquifer. Filter by terrain region and coordinates to track river reaches.

```powershell
& $engine inspect runs\bank-storage.genesis --water-series 45 | Set-Content runs\bank-water-series.csv
& $engine inspect runs\bank-storage.genesis --bank-series 45 | Set-Content runs\bank-cell-series.csv
```

Use **--flow-series DAYS east|south CUT FIRST LAST** to measure surface discharge across a grid cross section. An `east` section lies between columns `CUT` and `CUT + 1` and spans rows `FIRST` through `LAST`, inclusive. A `south` section lies between two rows and spans columns. Coordinates start at zero. Results include water and advected salt in each direction, plus net water volume and mean net discharge per day. This lets a tidal cycle register in both directions even when net discharge is small. Salt mixing, groundwater flow, and direct exchange with the offshore reservoir are outside this gauge. The replay leaves the source save intact.

```powershell
& $engine inspect runs\bank-storage.genesis --flow-series 45 east 50 17 23 | Set-Content runs\river-mouth-flow.csv
```

In the seed-17 trial, banks discharged about 82,262 m³ across the watershed over the day after the day-125 save, including 15,487 m³ into cells marked as river. Bank transfers reconciled for water, salt and nutrients, and the split and uninterrupted saves matched byte-for-byte.

In the separate seed-42 regional-air trial at day 400, banks delivered about 995 m³ to river cells over the sampled day. Lower river cell (48, 20) received 177 m³ from banks and no rain. The upstream sample at (5, 20) remained dry. The headless run averaged 8.02% total CPU and peaked at 12.09 MiB of working memory.

**--erodible-deposits** enables geomorphology and gives sediment above the founding soil thickness a higher erosion rate once flowing water exceeds the local shear threshold. The rule applies to any qualifying deposit, including a sill overtopped by pond water. Carrying capacity still limits how much sediment enters suspension. The engine accounts for scoured material as it moves downstream and settles. This prototype treats all excess thickness as loose sediment and uses a provisional erosion rate at the 100 m grid scale. [USGS observations of overtopping and breach erosion](https://pubs.usgs.gov/publication/70157351)

In a controlled 25-day transect, the erodible sill lowered by over 5 cm relative to the reference and released more than 5,000 m³ of additional water. The lower-water case stayed below the sill and retained its original crest. All three material budgets were checked in the overtopping run.

In the seed-0 seasonal watershed at day 125, cumulative erosion was 1,144 m³ with erodible deposits and 1,124 m³ with the reference rule. The measured sediment inventory was 19,200,000 m³ in both runs. The erodible-deposit checkpoint replayed byte-for-byte.

```powershell
& $engine new runs\evolving-terrain.genesis --geomorphology --nutrients --ticks 240000
& $engine inspect runs\evolving-terrain.genesis --csv | Set-Content runs\elevation.csv
```

A controlled three-cell basin test confirmed that deposition can block the outlet and retain upstream water. Long-run watershed results so far measure gradual elevation changes, with no naturally formed lake or channel switch observed in those runs.

### Experimental shallow soil recharge

Use **--soil-recharge** at founding to hold surface infiltration in an unsaturated soil store. The store covers the upper 0.6 m of soil, with a water capacity of 12% of the portion above the water table. Saturated aquifer cells still use direct hydraulic exchange with the surface. Soil water drains before new infiltration each tick. The drainage rate rises with soil saturation and local permeability. If a rising water table reduces the available space, some soil water moves into groundwater and any remaining excess returns to the surface.

The soil starts empty and carries the salt, nutrients, dissolved gases, and carbonate solutes in each parcel. This is a one-layer experiment with provisional parameters. By default roots use the groundwater model. Evaporation within the unsaturated soil, deeper layers, and calibration across terrains are future work. [USGS unsaturated-zone flow reference](https://pubs.usgs.gov/publication/tm6A19)

Use **--soil-root-uptake** to enable vegetation and shallow recharge together with root access to the shallow liquid store. Available liquid and accessible groundwater jointly determine moisture and salinity. Roots take up water and nutrients in proportion to each source's available supply. Salt, dissolved gases and carbonate remain in the liquid. A small shallow water reserve carries these solutes, and pore ice stays in place. The soil budget reports the signed canopy exchange. Compare with **--vegetation --soil-recharge** at matched settings. This experiment uses one root allocation rule across the map. [Root uptake and seasonal soil moisture study](https://doi.org/10.1029/2022WR033814)

```powershell
& $engine new runs\soil-recharge.genesis --soil-recharge --tributary-terrain --bank-storage --seed 73 --ticks 960
& $engine inspect runs\soil-recharge.genesis --ground-series 7 8 12 12 17 | Set-Content runs\soil-recharge.csv
```

In the groundwater report, `infiltration` counts water received by the aquifer, including `soil_recharge`. The latter also appears in the soil budget for reconciling its own inventory. `soil_capture` counts entry from the surface, and `soil_overflow` counts water returned there. Snapshot CSVs and the native viewer show the current soil inventory separately from the water table. Soil recharge saves require a reader that supports the new store.

Use **--frozen-soil** to enable shallow recharge and heat. The first temperature node below the radiating surface supplies the heat for thaw and receives heat as water freezes. Salt lowers the freezing temperature. Pore ice is stored as water equivalent, and dissolved salt, nutrients, gases and carbonate remain in the liquid. Ice occupies storage room and reduces the vertical hydraulic exchange and slow drainage. When rising groundwater squeezes water out of the shallow store, the displaced water is liquid.

The snapshot CSV and cell inspector show liquid soil water and pore ice separately. The daily `--budget` and `--ground-series` reports track freezing, thaw and the remaining ice. Compare with **--soil-recharge --thermal** under matching conditions. The cubic flow reduction is provisional. The model uses one representative soil temperature and does not resolve frost heave, ice lenses, or heat carried by infiltrating water. Checkpoints with pore ice require an updated reader. [Measured infiltration during thaw](https://doi.org/10.2136/vzj2011.0188) · [Frozen-soil conductivity model](https://doi.org/10.1029/2008WR007012)

Use **--snowmelt-series DAYS MIN_X MIN_Y MAX_X MAX_Y** to trace the snow already on the ground inside a rectangle in a saved world. The report samples the opening tick and each following simulated day. The snow tag follows transfers in proportion to its share of each donor store. It follows refreezing, thaw, shallow recharge, cave flow and surface routing. Snow and rain that arrive later dilute the tag. The original checkpoint stays untouched.

```powershell
& $engine inspect runs\snow-study.genesis --snowmelt-series 10 0 15 15 25 | Set-Content runs\snowmelt.csv
```

Only the snow in the source rectangle is tagged, and the report counts its destinations across the whole map. Use a snowpack-enabled save. Evaporation, offshore export and net organic production end the tag's path. The balance compares tagged water still on the map plus those exits against the initial pack. Cumulative routing and recharge measure passages and can count the same water more than once.

`first_groundwater_m3` counts tagged water the first time it enters groundwater anywhere in the map. `first_groundwater_via_soil_m3` gives the portion that first entered from shallow soil. The total that reached groundwater, the water still on the map awaiting first arrival, and the exits before first arrival sum to the opening tagged volume. The first-arrival balance reports the residual of that sum.

Use **--precipitation-trace-series DAYS START_TICK END_TICK rain|snow|both MIN_X MIN_Y MAX_X MAX_Y** to start with an empty tag and follow selected precipitation from the upper air. For a save at tick 672, the following traces four days and admits rain and snow arriving at ticks 768 through 863 in the selected cells.

```powershell
& $engine inspect runs\snow-study.genesis --precipitation-trace-series 4 768 864 both 20 16 29 26 | Set-Content runs\storm-trace.csv
```

The engine tags water at arrival in the surface liquid or snowpack, after in-flight phase changes and vapor losses. The opening tick shown for each step determines whether the arrival is inside the window. An earlier cloud release can therefore arrive during the window. Local lower-air condensation is outside the upper-air source. Select a save with upper-air precipitation enabled. `cumulative_tagged_rain_input_m3` and `cumulative_tagged_snow_input_m3` accumulate the admitted volumes and supply the denominator for first-arrival fractions. An evaporated parcel ends its tracked path. A later arrival during the window is a new admission, even if some of that water previously evaporated.

Both reports append `cumulative_transpired_m3` and `cumulative_canopy_retained_m3` for worlds with vegetation. Transpiration is part of `cumulative_evaporated_m3`. Water converted into net organic production is a cumulative exit in the balance. `cumulative_canopy_uptake_from_soil_m3` and `cumulative_canopy_uptake_from_groundwater_m3` break down the same withdrawals by their source. Water released by decomposition offsets canopy demand during that step, and the diagnostic ends tracking at net incorporation into biomass or at the first return to vapor.

### Optional nutrient cycle

Create a separate world with **--nutrients** to try dissolved uptake, tissue storage and recycling. Nutrient rides with liquid water, stays behind during evaporation, and enters wet cells from decomposing detritus. Organisms need enough energy and stored nutrient to divide. Each offspring receives a share of the parent's material. Death returns the organism's remaining nutrient to detritus where it dies.

```powershell
& $engine new runs\nutrients.genesis --nutrients --ticks 12000
& $engine inspect runs\nutrients.genesis --budget | Set-Content runs\nutrients-budget.csv
& $engine resume runs\nutrients.genesis --ticks 12000
```

The checkpoint records which model it uses. Existing watershed saves and newly founded worlds without the flag use the reference model. Nutrient-enabled inspection reports the watershed-wide nutrient inventory and adds dissolved nutrient columns to the per-cell budget. Its biological exchange column reports mineralization minus uptake at the surface.


### Experimental partner-based reproduction

The reference population divides asexually. Use **--paired-reproduction** when starting a world to require two distinct adult neighbors with compatible salinity preferences. A birth also needs suitable habitat and enough energy from both parents. With **--nutrients**, both parents contribute tissue nutrients. The probability of an attempt depends on each parent's inherited reproductive drive and local habitat, and a suitable empty cell must be available.

Children inherit a blend of four traits from both parents. A separate mutation step can change one trait. The per-cell CSV and birth-event CSV report the second parent's ID and the child's reproductive drive. The mutation count excludes changes caused by blending parental traits.

```powershell
& $engine new runs\paired-life.genesis --paired-reproduction --seed 42 --ticks 12000
& $engine inspect runs\paired-life.genesis --life-series 960 96 | Set-Content runs\paired-life-series.csv
& $engine inspect runs\paired-life.genesis --events 10 | Set-Content runs\paired-life-events.csv
```

Founding settings are stored in the checkpoint. Maturity, compatibility, and energy thresholds are provisional. This experiment gives us a way to measure reproduction, inheritance, and extinction before adding mate-seeking behavior, more elaborate genetics, and different reproductive strategies.

### Optional changing atmosphere

Found a world with **--atmosphere** to track nitrogen, oxygen, carbon dioxide and water vapor. Dry gas species mix between neighboring columns. Their dissolved forms travel with liquid water. Air–water exchange responds to local partial pressure and dissolved concentration, and can absorb or release each dry gas. The founding pressure and mix are configurable, and the checkpoint stores the evolving inventories.

```powershell
& $engine new runs\evolving-air.genesis --atmosphere --geomorphology --nutrients --founding-air-pressure-pa 82000 --founding-o2-ppm 120000 --founding-co2-ppm 2100 --ticks 12000
& $engine inspect runs\evolving-air.genesis --csv | Set-Content runs\air.csv
```

The example starts with 12% dry oxygen and 2,100 ppm dry carbon dioxide. Nitrogen fills the remainder. The summary reports dry percentages. The CSV reports pressure and wet mole fractions, including water vapor. Gas exchange uses reference solubilities at 25 °C. The optional vegetation, volcano, and cave chemistry modes exchange carbon with their own inventories. The optional greenhouse model uses local CO₂ to adjust heat exchange. Ocean carbonate reactions and other forms of rock weathering are later stages. [NIST nitrogen solubility](https://webbook.nist.gov/cgi/cbook.cgi?ID=C7727379&Mask=10) · [NIST oxygen solubility](https://webbook.nist.gov/cgi/cbook.cgi?ID=C7782447&Mask=10) · [NIST carbon dioxide solubility](https://webbook.nist.gov/cgi/cbook.cgi?ID=C124389&Mask=10)


### Optional fault mechanics

Use **--tectonics** to include a coarse, seeded dipping fault. Slow loading and creep change each patch's stress. A patch slips when local stress crosses frictional resistance. Slip transfers stress to nearby patches and changes elevation on both sides of the fault. Water routes across the new elevation on subsequent ticks.

```powershell
& $engine new runs\fault-study.genesis --tectonics --geomorphology --seed 0 --ticks 1070000
& $engine inspect runs\fault-study.genesis
& $engine inspect runs\fault-study.genesis --basins | Set-Content runs\fault-basins.csv
```

The seed 0 reference run recorded a first modeled rupture at day 10,866 and 2.53 cm of maximum rock displacement. A replay paused one tick earlier and reached a byte-identical final checkpoint. The solver estimates changes in stress and surface shape. Seismic waves, shaking damage, regional plate evolution, and groundwater feedback at fault depth remain outside this module. [USGS effective stress and friction](https://pubs.usgs.gov/publication/70178113)

### Optional volcanic vents

Use **--volcanism** to model a seeded magma chamber and enable atmospheric accounting. Heat input, cooling, melt fraction and pressure determine whether it extrudes. Each extrusion transfers rock to the vent cell and CO₂ to the local air, drawing both from chamber inventories. The resulting relief changes the local drainage surface. Ash and interactions between chambers and faults remain future work. [USGS magma-reservoir pressure](https://pubs.usgs.gov/pp/1867/g/pp1867g.pdf) · [USGS eruption dynamics](https://pubs.usgs.gov/pp/1801/downloads/pp1801_Chap8_Mangan.pdf)

```powershell
& $engine new runs\volcano-study.genesis --volcanism --geomorphology --seed 0 --ticks 12000
& $engine inspect runs\volcano-study.genesis
& $engine inspect runs\volcano-study.genesis --csv | Set-Content runs\volcano-cells.csv
```

Seed 0 deposited about 260,000 m³ of rock and released 13.46 million moles of CO₂ by tick 12,000. Seeds 42 and 99 stayed quiet over the same interval. The CSV reports deposit height. The summary reports extrusion steps, reservoir temperature, melt fraction, and transferred CO₂.

Use **--lava-flow** to enable the chamber and allow erupted lava to flow over the terrain. Hot lava moves downhill with its stored heat. Cooling reduces its mobility until it solidifies. The deposited thickness changes the surface seen by subsequent hydrology updates. The model measures heat released to a reference environment. It does not yet heat the simulated air or water with that energy. [Harris and Rowland lava thermo-rheology model](https://www.soest.hawaii.edu/earthsciences_archive/FACULTY/ROWLAND/pdfs/FLOWGO.pdf)

```powershell
& $engine new runs\lava-study.genesis --lava-flow --geomorphology --seed 0 --ticks 12000
& $engine inspect runs\lava-study.genesis --csv | Set-Content runs\lava-cells.csv
```

At tick 12,000, the seed 0 flow left at least 1 mm of rock in six cells, with the thickest off-vent deposit about 19 cm. The split run matched the continuous checkpoint, and a controlled replay passed while rock was still molten. The run used 7.75% total CPU on average and peaked at 9.97 MiB working set.

### Optional seasonal sunlight

Use **--seasons** to derive sunlight from the sun's angle over the watershed. The prototype uses a circular, 384-day orbit, 22° of axial tilt, and a watershed at 38° north. The simulation calendar begins at the northward equinox. Sunlight drives the existing evaporation and habitat rules, and inspection reports daylight length and orbital phase. The site, tilt and year length are provisional engine constants. Temperature and clouds remain separate model work. [FAO daylight and solar geometry](https://www.fao.org/4/X0490e/x0490e07.htm) · [NASA axial tilt and seasons](https://science.nasa.gov/science-research/earth-science/milankovitch-orbital-cycles-and-their-role-in-earths-climate/)

```powershell
& $engine new runs\seasonal-study.genesis --seasons --atmosphere --geomorphology --nutrients --ticks 73728
& $engine inspect runs\seasonal-study.genesis
```

The seed 42 comparison reported 14.45 hours of daylight at northern summer solstice and 9.55 in winter. After two simulated years, the test river cell held 0.120 m of water, the lake center held 7.175 m of fresh water, and the sampled coast held 29.98 kg/m³ dissolved salt.

The test population can go extinct. By day 400, seed 0 had 486 living organisms with the reference day cycle and none with the seasonal cycle in the otherwise matching coupled run. The reduced seed 0 seasonal case also went extinct. The coupled seasonal seed 42 control had 226 survivors.

### Optional slope failure

Use **--landslides** to include shallow soil failures and enable sediment accounting. The steepest neighboring downhill slope, soil thickness, cohesion, and local groundwater head determine whether soil moves. A failing cell transfers soil to the lower cell, and displaced pore water arrives there as runoff with its dissolved salt, nutrient, and gases. The same terrain held when dry and failed when saturated in a controlled test. A save immediately before the failure reproduced the final state byte-for-byte. The module checks slopes each simulated day on the 100 m grid and approximates travel as one neighboring cell per check. [USGS infinite-slope model](https://pubs.usgs.gov/of/2004/1348/ofr20041348_pamphlet_Revision.pdf)

```powershell
& $engine new runs\slope-study.genesis --landslides --nutrients --tectonics --volcanism --seasons --seed 0 --ticks 38400
& $engine inspect runs\slope-study.genesis
```

The seed 0 comparison with all optional processes had no qualifying slope failures in its first 400 days. The summary reports the counts and volume of any transfers.

Use **--root-stability** to enable rooted vegetation and slope movement together. Live cover adds apparent cohesion to shallow soil, with a smaller contribution at greater depth. Groundwater pressure still reduces stability. The reinforcement strength and depth are provisional. This mode uses a new checkpoint version and can be selected when founding a world.

```powershell
& $engine new runs\rooted-slopes.genesis --root-stability --seasons --seed 42 --ticks 12000
& $engine inspect runs\rooted-slopes.genesis
```

### Optional rooted vegetation

Use **--vegetation** to enable rooted cover, atmospheric gases and nutrients. Seeded land cells grow or lose cover according to local sunlight, root-zone water, dissolved salt, inundation and mineral supply. Photosynthesis takes water and CO₂ into organic storage and releases O₂. Decomposition releases water, CO₂ and mineral nutrient. Transpiration transfers root-zone water to the vapor store. The water and nutrient totals include their organic equivalents when this mode is active. This aggregate module starts with seeded plants and does not yet model seed dispersal, roots reinforcing slopes, or plant evolution. **--no-life** starts the same physics with no plants or test organisms. [NASA carbon cycle](https://science.nasa.gov/earth/earth-observatory/the-carbon-cycle/) · [USGS evapotranspiration](https://www.usgs.gov/publications/evapotranspiration-terminology-and-definitions)

```powershell
& $engine new runs\canopy-study.genesis --vegetation --seasons --landslides --seed 42 --ticks 57600
& $engine inspect runs\canopy-study.genesis --csv | Set-Content runs\canopy-cells.csv
```

After 600 days, cover exceeded twice the founding fraction in 167 cells and fell below half in 1,534 cells. The peak local cover was 40%. Organic carbon increased by 3.62 million moles, including live plants and litter. The run used 7.70% total CPU on average and peaked at 10.27 MiB working set. The continuous and split checkpoints matched.

Use **--plant-dispersal** to let established rooted cover send a small share of its biomass into neighboring cells. Root-zone water, salinity, flooding, and available space determine which transfers establish live cover. Transfers conserve the organic carbon, water, and nutrients contained in the biomass. The model represents local establishment with aggregate biomass. Dormant seed banks, long-distance dispersal, and plant inheritance remain future work.

### Optional offshore tides

Use **--tides** to add a finite offshore water reservoir beyond the east edge. Two provisional astronomical constituents vary the offshore head. The difference between offshore and local head determines the direction of water transfer. Salt, mineral nutrient and dissolved gases follow water when their models are active. The full-system ledger includes the offshore reservoir. Storm surge, oscillatory momentum and regional ocean circulation remain future work. [NOAA harmonic constituents](https://tidesandcurrents.noaa.gov/about_harmonic_constituents)

```powershell
& $engine new runs\tidal-study.genesis --tides --atmosphere --nutrients --geomorphology --ticks 24000
& $engine inspect runs\tidal-study.genesis
& $engine inspect runs\tidal-study.genesis --budget | Set-Content runs\tidal-budget.csv
```

In the seed 42 trial, a sampled eastern coastal cell changed depth by 1.28 m between the first sampled high and low stages. Water moved both shoreward and seaward. After 250 days, the sampled river still flowed, the lake was fresh, and the sampled coast remained saline. Full-system rounding drift was about 0.0003 m³ water and 0.008 kg salt. Continuous and split checkpoint hashes matched.

Use **--cell-series TICKS STEP X Y [X Y ...]** for subdaily measurements at one or more grid cells. The CSV includes the saved tick, each sampling tick, and the final tick even when the interval does not divide the requested duration. It reports bed elevation, surface depth and head, groundwater head, salinity, and offshore head when tides are active. Station coordinates start at zero. The replay leaves the checkpoint untouched.

```powershell
& $engine new runs\estuary.genesis --estuary-terrain --tides --bank-storage --seed 17 --ticks 12000
& $engine inspect runs\estuary.genesis --cell-series 1344 4 63 20 50 20 47 20 24 20 | Set-Content runs\estuary-stations.csv
```

### Optional ground and air heat

Use **--thermal** to track surface heat, three deeper soil layers, lower-air temperature and latent heat in water vapor. Radiation and heat exchange change each local temperature. Evaporation consumes surface heat and responds to the local vapor deficit. The lower air exchanges sensible heat with neighboring cells. The ledger accounts for heat exchanged with deeper ground and the cloud layer above the simulated air. Thermal properties and effective surface-water heat capacity come from founding conditions. Liquid-water heat transport and evolving cloud radiation are later stages. [NOAA GFDL surface heat balance](https://www.gfdl.noaa.gov/bibliography/related_files/Manual_of_the_E-Physics.pdf) · [FAO saturation vapor pressure](https://www.fao.org/4/X0490e/x0490e07.htm)

```powershell
& $engine new runs\heat-study.genesis --thermal --seasons --vegetation --tides --geomorphology --seed 42 --ticks 38400
& $engine inspect runs\heat-study.genesis --csv | Set-Content runs\heat-cells.csv
```

The 400-day seed 42 trial kept the sampled river wet and the lake fresh. At the sampled solstice noons, lower-air temperatures ranged from 279.41–299.01 K in summer and 275.04–289.90 K in winter. The split run matched the uninterrupted checkpoint.

### Optional surface ice

Use **--ice** to enable the thermal model and allow surface water to freeze and thaw. Phase changes draw from the local heat ledger, while salt stays in the remaining liquid. Ice cover reflects more sunlight and reduces local evaporation and gas exchange. The stored thickness is reported as water equivalent. The model keeps ice in place and does not yet simulate snowfall, drifting sea ice, or glacier flow. Its dilute freezing approximation has a limited range for concentrated brines. [TEOS-10 seawater thermodynamics](https://www.teos-10.org/pubs/TEOS-10_Manual.pdf)

The [experimental ground snowpack](#experimental-ground-snowpack) adds snowfall and meltwater. Winter storms, avalanches, and validation of snowmelt flooding are future work. [Weather roadmap](../WORLD_DYNAMICS.md#3-atmosphere-climate-and-severe-weather)

```powershell
& $engine new runs\ice-study.genesis --ice --seasons --vegetation --tides --geomorphology --seed 42 --ticks 38400
& $engine inspect runs\ice-study.genesis --csv | Set-Content runs\ice-cells.csv
```

At the winter solstice sample, 120 cells had at least 1 mm water equivalent of ice. The thickest deposit was 1.29 cm water equivalent. Total ice fell from about 11,569 m³ water equivalent at that sample to 274 m³ by early spring. A checkpoint taken during winter reproduced the final state byte-for-byte.

### Experimental ground snowpack

Use **--snowpack** to enable temperature-driven condensation and a separate ground snow store. The lower-air temperature partitions precipitation arriving at each cell, and the model transfers the latent heat of freezing into the air. Cover reflects more sunlight. Available sensible heat in the top soil layer limits melt, and meltwater enters surface storage for runoff and infiltration. Combine with **--seasons** for changing daylight or **--ice** for surface-water freezing.

**--climate-offset-k N** shifts the founding air, soil and deep thermal boundary by an integer from −40 to +40 K. It is a control for cold and warm comparison runs. The checkpoint stores the resulting temperatures and thermal boundary.

```powershell
& $engine new runs\snow-study.genesis --snowpack --seasons --ice --finite-rain-evaporation --climate-offset-k -20 --no-life --seed 42 --ticks 27840
& $engine inspect runs\snow-study.genesis --map snow
& $engine inspect runs\snow-study.genesis --budget | Set-Content runs\snow-budget.csv
```

The snow map and per-cell CSV report water equivalent. The daily budget reports initial and final snow storage, snowfall, meltwater, and the snow balance. Use **--water-series** for a breakdown by terrain type or **--ground-series** to compare snow changes, subsoil temperature, infiltration, and groundwater exchange in the same area. The water series `rain_m3` column counts all precipitation reaching the ground, including snow.

Use **--snow-insulation** to enable the pack and add thermal resistance below the modeled surface. As snow deepens, less heat passes through the snow-covered portion of the cell. Bare and snow-covered areas conduct in parallel. The experiment assumes a density of 250 kg/m³ and a conductivity of 0.15 W/(m·K). It uses the existing surface temperature for radiation and melt. Snow with independent temperature layers, compaction, in-cloud ice, wind redistribution, and avalanches remain on the roadmap. Checkpoints with insulation require a reader that supports the new rule. [Sturm and colleagues on snow conductivity](https://www.cambridge.org/core/journals/journal-of-glaciology/article/thermal-conductivity-of-seasonal-snow/7888DCB1F06AFFC755B6D4D567833925)

Use **--falling-snow** to enable the snowpack and two-layer cloud model. As precipitation leaves cold upper air, freezing transfers heat to that air. Snow can sublimate into dry lower air or melt using heat from warm lower air. Both processes cool the lower layer. Liquid precipitation can still evaporate as it falls. In `--budget` and `--ground-series`, the four additional `upper_snow` columns give the water equivalent formed aloft, melted, sublimated, and delivered to the pack. Ground precipitation totals count both rain and snow. For a comparison with ground-only precipitation partition, use **--warm-clouds --snowpack** with otherwise matching settings. The model processes a fall within one tick and uses two air layers. Cloud ice growth, resolved flight time, refreezing into sleet, and freezing rain are future work. [NWS on winter precipitation types](https://www.weather.gov/lmk/winter-precip)

Sublimation approaches ice saturation below freezing and uses the liquid saturation curve in warmer air. It consumes available moisture capacity before liquid-drop evaporation. Treat the resulting phase fractions as experimental until the fall rates have been tested against cloud height, particle size, and humidity. Checkpoints created with **--falling-snow** require a reader that supports the new rule.

Use **--finite-snow-flight** to enable falling snow and finite rain evaporation. The model uses a 1 km air column and a representative snow fall speed of 1 m/s. Snow formed in one 900-second tick spends its final 100 seconds falling in the next tick. Snow and rain share the available vapor capacity while both are falling. Snow can melt at a finite rate, and the resulting rain reaches the ground in the current tick after any modeled evaporation. The model uses one representative particle per phase, averaged lower-air conditions, and vertical fall within the source cell. [Snow aggregate fall speeds](https://doi.org/10.1175/JAM2489.1) · [Snow sublimation observations and model](https://repository.library.noaa.gov/view/noaa/31613)

The saved world includes the snow still aloft. Use **--budget** or **--ground-series** to measure initial and final airborne snow and the balance after formation, melt, sublimation and ground arrival. For a matched control, use **--falling-snow --finite-rain-evaporation**. A checkpoint using **--finite-snow-flight** requires an engine build that supports the in-flight store.

Use **--snow-wind-drift** to enable finite snow flight and horizontal transport of solid precipitation. The model holds the source cell's lower-air wind fixed for each descent segment. It moves the previous cohort for the final 100 seconds before applying its remaining exchange with air. Snow surviving the new 900-second segment moves afterward and remains in flight at the destination. Each parcel is distributed among adjacent destination cell centers and retained inside the watershed at closed edges. `upper_snow_drift_m3` reports net gain from horizontal drift in the cell or selected region. [Radar and station observations of drifting snowfall](https://acp.copernicus.org/articles/25/9999/2025/)

Use **--rain-wind-drift** to enable the cloud model, finite rain evaporation and horizontal transport of rain. The control is **--warm-clouds --finite-rain-evaporation**. Vapor exchange happens in the source column. The surviving liquid, including any melted snow, travels using the source lower-air wind, and then enters the ground budget at its destination. The default descent lasts 200 seconds. Storm traces and viewer samples use the destination. `upper_rain_drift_m3` reports the cell or region's net gain through rain drift. [Raindrop trajectory study](https://amt.copernicus.org/articles/15/5861/2022/)

Use **--rain-drop-diameter-um N** with an integer from 1000 to 2500 to enable finite evaporation with a chosen representative diameter. The radius controls the evaporation rate. A terminal-velocity fit supplies the descent time through the 1 km air column for both evaporation and wind drift. The default keeps the original 1.4 mm diameter and fixed 5 m/s speed. An explicit diameter of 1400 µm uses the fit. The chosen value persists through resume. This experiment uses one size across the map, with fixed ventilation and no drop-size distribution. [Atlas, Srivastava and Sekhon's fall-speed analysis](https://doi.org/10.1029/RG011i001p00001)

Use **--rain-drop-spectrum** for a three-size comparison. Liquid starts in 1.0, 1.4 and 2.5 mm drops with fixed water-volume fractions of 25%, 50% and 25%. The sizes compete for vapor capacity during each shared part of the fall, and each size uses its own descent time for wind drift when enabled. Finite-flight snow can use the same local vapor capacity. Meltwater uses the middle size as a proxy. The fractions are experimental and fixed across the map. The model choice persists in the checkpoint. Choose a spectrum or a single diameter when founding a world. [Marshall and Palmer's raindrop size measurements](https://www.atmos.albany.edu/facstaff/rfovell/ATM562/marshall-palmer-1948.pdf)

### Optional CO₂ heat feedback

Use **--greenhouse** to enable atmospheric inventories and the heat model, with local CO₂ changing longwave exchange. The prototype applies an Earth-like logarithmic perturbation around 500 ppm and caps the formula at 100 and 3,000 ppm. Local CO₂ changes from water exchange, plants, or volcanoes then affect surface temperature and evaporation. The adjustment represents part of the radiative boundary. Water vapor, clouds, aerosols, and the planetary radiation spectrum need further models. [Myhre and colleagues on CO₂ radiative forcing](https://agupubs.onlinelibrary.wiley.com/doi/abs/10.1029/98GL01908)

```powershell
& $engine new runs\co2-study.genesis --greenhouse --ice --seasons --tides --no-life --founding-co2-ppm 1000 --seed 42 --ticks 12048
& $engine inspect runs\co2-study.genesis --map heat
```

With the same seed and physical options, the 1,000 ppm founding run was 0.58 K warmer across the surface on average than the 250 ppm founding run at tick 12,048. The higher-CO₂ run reproduced exactly after a pause.

### Optional cave chemistry

Use **--karst** to model calcite dissolution and precipitation along the founding cave. Dissolved carbonate and calcium travel with liquid water. Changes in wall volume adjust the cave roof and flow resistance. The chemistry uses a dilute-water equilibrium at a fixed reference temperature. [USGS PHREEQC carbonate groundwater example](https://water.usgs.gov/water-resources/software/PHREEQC/documentation/phreeqc3-html/phreeqc3-65.htm) · [Witherspoon and colleagues on fracture flow](https://agupubs.onlinelibrary.wiley.com/doi/10.1029/WR016i006p01016)

```powershell
& $engine new runs\karst-study.genesis --karst --geomorphology --tides --nutrients --no-life --seed 42 --ticks 48000
& $engine inspect runs\karst-study.genesis --csv | Set-Content runs\karst-cells.csv
```

In the 500-day trial, the cave lost 28.43 m³ of calcite, and dissolved calcium reached the spring. The resumed and uninterrupted checkpoints matched byte-for-byte. The per-cell CSV shows cave-water pH and calcite saturation wherever the dilute model can evaluate liquid water. Precipitation was verified in a controlled chemistry test.

A separate seed 0 run combined cave chemistry, tides, lava, tectonics, landslides, seasons, vegetation, ice, and greenhouse feedback for 12,048 ticks. It matched its resumed checkpoint, retained freshwater and marine habitats, and used 8.25% total CPU and 11.54 MiB peak working set on the project PC.

### Experimental thermal wind

Use **--thermal-wind** to enable the heat model and let lower-air temperature differences redirect vapor. Adjacent cells add a drift toward the warmer column to a weak regional onshore flow. A strong enough temperature contrast can reverse that flow. The CSV reports signed east and south drift fractions per tick. The model approximates near-surface convergence and keeps the existing rain parameterization. [NOAA explanation of thermal breezes](https://www.noaa.gov/jetstream/ocean/sea-breeze)

```powershell
& $engine new runs\wind-study.genesis --thermal-wind --seasons --tides --seed 42 --ticks 24000
& $engine inspect runs\wind-study.genesis --csv | Set-Content runs\wind-cells.csv
& $engine inspect runs\wind-study.genesis --budget | Set-Content runs\wind-budget.csv
```

After 250 days in the seed 42 trial, the upstream sample held 4.6 cm of water, the lake was fresh, and the coastal sample held 28.0 kg/m³ of salt. The matched fixed-wind trial held 12.2 cm at the upstream sample. The split run reproduced the final checkpoint byte-for-byte. The largest per-cell vapor residual over the inspected day was below 10⁻¹² m³. Rainfall totals and their distribution depend on this experimental transport rule.

### Experimental temperature-driven condensation

Add **--thermal-condensation** when starting a world to calculate saturation from lower-air temperature. Excess vapor condenses into surface water and its latent heat warms the air. A warmer surface can evaporate into the same column during that tick. Both fluxes are calculated from the vapor present at the start of the tick. The approximation assumes a one-kilometre air column and deposits condensate immediately at the surface. A provisional six-hour exchange with a fixed-temperature upper-air reservoir contributes to the external heat ledger. Cloud dynamics and precipitation travel require separate models. [FAO saturation vapor pressure](https://www.fao.org/4/x0490e/x0490e07.htm)

```powershell
& $engine new runs\condensation.genesis --thermal-condensation --thermal-wind --seasons --ticks 12000
```

The temperature-driven runs reached day 400, but the thermal-wind run still held only 10 mm at the upstream sample and reached 327.74 K in its warmest air cell. With the same condensation rule and fixed wind, the sampled depth was 64 mm while the warmest air cell still reached 325.44 K. The wind comparison alone does not resolve the heating. The per-cell CSV exposes lower-air saturation capacity and relative humidity for this experiment.

**--upper-air** adds a separate upper moisture store and enables the temperature-driven rule. Vapor mixes vertically and the upper layer carries it east, opposite to the prescribed onshore component below. The cooler upper layer can contribute rain. The heat ledger counts upper vapor's latent energy and records the heat released by upper rain in the unresolved upper atmosphere. Prescribed return flow and upper temperature make this a water and heat bookkeeping experiment. Pressure-driven motion and falling-rain evaporation remain future work.

```powershell
& $engine new runs\upper-air.genesis --upper-air --thermal-wind --seasons --ticks 12000
& $engine inspect runs\upper-air.genesis --budget | Set-Content runs\upper-air-budget.csv
```

With the evolving preset plus **--upper-air**, the warmest lower-air cell at day 400 was 300.67 K, down from 327.74 K in the single-layer condensation run. The upstream sample at (5, 20) went dry, while the lake center held 5.38 m of fresh water and the coastal sample held 33.03 kg/m³ salinity. Over the next simulated day, the western ten columns received about 3,594 m³ of rain compared with 35,303 m³ in the single-layer run. A fixed-wind upper-layer control stayed below 298 K at day 400 but left only 0.30 mm of surface water at the upstream sample. The thermal-wind upper-layer run replayed byte-for-byte after a pause. The largest upper-layer water balance error for an individual cell over the inspected day was about 6.6 × 10⁻¹³ m³. The distribution of rainfall and upstream recharge still need validation.

**--rain-recycling** enables the upper layer and allows its falling rain to evaporate through unsaturated lower air. Evaporation draws heat from the lower air. It stops at saturation or when the available rain is exhausted, and the remaining rain reaches the surface. The water budget reports gross upper condensation, evaporated falling rain, and surface rain. This option assumes rapid contact between rain and air. [NOAA evaporative cooling](https://www.weather.gov/lmk/winter-precip)

Use **--finite-rain-evaporation** to limit evaporation to the time drops spend crossing the lower air. This experimental rule assumes a single drop radius of 0.7 mm and a 1 km fall at 5 m/s. It uses local vapor deficit and a fixed ventilation factor to estimate the mass a drop loses in flight, then enforces the existing cooling and saturation limits. A drop-size distribution, varying cloud-base height and downdrafts remain future work. [Raindrop evaporation model](https://journals.ametsoc.org/view/journals/apme/40/9/1520-0450_2001_040_1607_aasfre_2.0.co_2.xml)

```powershell
& $engine new runs\falling-rain.genesis --rain-recycling --thermal-wind --seasons --ticks 12000
& $engine inspect runs\falling-rain.genesis --budget | Set-Content runs\falling-rain-budget.csv
```

In a matched day-400 run with the evolving preset, the upper layer condensed 86,257 m³ over the following day and 67,236 m³ returned to the lower atmosphere before reaching the ground. The lowest air temperature in the day-400 snapshot was 275.37 K, compared with 289.07 K when upper rain fell directly onto the surface. The upstream river sample remained dry. The largest upper-layer balance error across the inspected cells was about 7.1 × 10⁻¹³ m³.

### Experimental pressure-driven winds

**--air-momentum** advances lower-air momentum on an 8 × 5 grid with 800 m spacing. Temperature differences contribute to a provisional pressure potential. The model conserves effective layer depth across reflecting boundaries, rotates winds with Coriolis acceleration, and applies bulk drag. Stability-limited substeps take place inside each fixed watershed tick. Water vapor follows the coarse fluxes and is redistributed within each underlying tile group. The fine grid retains local vapor diffusion. This mode takes precedence over **--thermal-wind**, and the upper layer still uses its prescribed return flow when enabled. Regional inflow and resolved vertical momentum remain further work. [Clawpack finite-volume fluxes](https://www.clawpack.org/riemann_book/html/Approximate_solvers.html) · [National Weather Service sea-breeze physics](https://www.weather.gov/chs/science)

```powershell
& $engine new runs\pressure-wind.genesis --air-momentum --rain-recycling --seasons --ticks 12000
& $engine inspect runs\pressure-wind.genesis --csv | Set-Content runs\pressure-wind-cells.csv
```

The CSV reports the effective air-layer depth and the eastward and southward wind components of each coarse column. Effective depth is a solver variable used to evolve pressure and motion.

In the seed-42 evolving watershed with **--rain-recycling** and **--air-momentum**, the strongest sampled wind was 0.055 m/s at day 400 and 0.079 m/s at the following noon. The day-400 lake center held 5.25 m of fresh water, the coast sample measured 33.08 kg/m³ salt, and the upstream river sample was dry. The maximum per-cell lower-vapor balance error over the next day was about 7.8 × 10⁻¹³ m³. The checkpoint replayed byte-for-byte across a pause. The run averaged 7.91% total CPU and peaked at 11.62 MiB working set on the project PC. Wind strength, inland precipitation and vertical exchange still need physical validation.

**--air-heat-transport** enables pressure-driven winds and carries sensible heat anomalies relative to 290 K in the same coarse fluxes as vapor. The net heat change of a coarse column is spread over its underlying cells. The budget CSV reports the signed transfer as `wind_sensible_heat_j` for each fine cell. This experiment retains fixed lower-air heat capacity and the existing fine-grid sensible diffusion. Compression work and conversion of wind energy into heat remain separate modeling work. [Clawpack conservative tracer transport](https://www.clawpack.org/riemann_book/html/Shallow_tracer.html)

```powershell
& $engine new runs\wind-heat.genesis --air-heat-transport --rain-recycling --seasons --ticks 12000
& $engine inspect runs\wind-heat.genesis --budget | Set-Content runs\wind-heat-budget.csv
```

In the seed-42 evolving watershed with wind heat transport and rain recycling, the day-125 split run matched the continuous checkpoint byte-for-byte. At day 400, the summed sensible heat moved by wind over the next simulated day differed from zero by about 1.5 J across 4.90 × 10¹³ J of absolute per-cell changes. The upstream sample remained dry while the lake center retained 5.25 m of fresh water. The last run segment averaged 7.87% total CPU and peaked at 12.00 MiB working set on the project PC.

**--air-gas-transport** enables the atmosphere and wind heat transport and adds nitrogen, oxygen and carbon dioxide as separately conserved lower-air tracers. A coarse column that loses gas removes it proportionally to fine-cell stocks. A column that gains gas spreads the gain evenly over its fine cells. The resulting local quantities feed the existing air-water gas exchange and optional greenhouse model. Wind still uses the thermal pressure potential and effective layer depth. Gas redistribution has yet to feed back into wind pressure or density.

```powershell
& $engine new runs\wind-gases.genesis --air-gas-transport --rain-recycling --seasons --ticks 12000
& $engine inspect runs\wind-gases.genesis --budget | Set-Content runs\wind-gases-budget.csv
```

The budget columns `wind_n2_mol`, `wind_o2_mol` and `wind_co2_mol` report signed transfers for each tile. They include numerical diffusion from the coarse flux solver. In the seed-42 evolving watershed, the continuous and resumed saves matched byte-for-byte at day 125. Over one simulated day starting at day 400, the net transfer for each gas was below one part per trillion of the sum of its absolute tile transfers. The upstream river sample remained dry. The final run segment averaged 8.20% total CPU and peaked at 11.96 MiB working set on the project PC.

**--air-circulation** enables lower-air wind, heat and dry-gas transport, a separate upper vapor store, and falling-rain evaporation. It uses the saved lower wind at the start of each tick to derive an opposing upper return flow across each coarse grid face. The convergence of the lower wind drives vapor upward and divergence brings it down. The upper and lower vapor ledgers record the same vertical transfer with opposite signs. The existing background exchange and upper condensation remain in use. This is a kinematic moisture closure with a fixed upper temperature rule and a bounded amount of transport per tick. Predicting upper-air momentum, vertical buoyancy, and transport of sensible heat and dry gases between layers requires additional state. [NWS convergence glossary](https://marine.weather.gov/glossary.php?word=CONVERGENCE) · [NWS sea-breeze overview](https://www.weather.gov/chs/science)

```powershell
& $engine new runs\circulation.genesis --air-circulation --seasons --ticks 12000
& $engine inspect runs\circulation.genesis --budget | Set-Content runs\circulation-budget.csv
```

In the budget CSV, `wind_vertical_vapor_m3` isolates the signed wind contribution already included in `upper_air_from_lower_m3`. Positive values move vapor from lower to upper air. `upper_air_routed_m3` is the net horizontal return-flow contribution to each cell.

At day 400 in the seed-42 evolving watershed, the next day's cell totals included 14,712 m³ of net uplift and 8,799 m³ of net downward transfer, both measured as liquid water equivalent. Upper horizontal transfers summed to within 2 × 10⁻¹⁰ m³ of zero, and the largest vapor ledger residual in either layer was about 5 × 10⁻¹³ m³ per tile. The western ten columns received 3,944 m³ of rain compared with 6,574 m³ under prescribed return flow. The sampled upstream river reached only 0.08 mm of surface water. Day-125 split and uninterrupted saves matched byte-for-byte. The last run segment averaged 8.23% total CPU and peaked at 11.97 MiB of working memory on the project PC.

**--warm-clouds** enables wind-driven circulation and stores upper-air temperature and suspended liquid water in each cell. Upper wind carries cloud water and sensible heat. Vertical wind exchanges sensible heat with lower air, and a slow heat exchange with the environment is recorded in the energy ledger. Condensation warms the upper layer and cloud evaporation cools it. Above a provisional threshold of 0.5 mm liquid equivalent, some cloud water falls as rain and can evaporate in the lower air. The model uses a fixed layer heat capacity, a reference temperature difference between layers, and a simplified warm-rain rule. Cloud radiation, ice and resolved buoyancy remain separate work. [Kessler's discussion of warm-rain conversion](https://www2.mmm.ucar.edu/wrf/site_linked_files/phys_refs/micro_phys/Kessler.pdf)

```powershell
& $engine new runs\warm-clouds.genesis --warm-clouds --seasons --ticks 12000
& $engine inspect runs\warm-clouds.genesis --csv | Set-Content runs\warm-clouds-cells.csv
& $engine inspect runs\warm-clouds.genesis --budget | Set-Content runs\warm-clouds-budget.csv
```

`cloud_from_vapor_m3` is the signed phase transfer. Together with `cloud_routed_m3` and `upper_air_rain_m3` it reconciles the change in suspended cloud water. The upper vapor budget uses the phase transfer, and the lower vapor and surface budgets still track how much upper precipitation reaches each layer.

In the seed-42 evolving trial, the split and uninterrupted saves matched at day 125. Over one day starting at day 400, about 240,305 m³ of water fell from the cloud layer and about 218,760 m³ evaporated before reaching the surface. The largest cloud-water ledger residual was about 1.7 × 10⁻¹³ m³ per tile. At the day-400 snapshot all cells held 1.13–1.28 mm of suspended cloud water, and the sampled upstream river held only 0.014 mm of surface water. Cloud persistence and inland recharge still need validation. The last run segment averaged 8.20% total CPU and peaked at 11.95 MiB of working memory on the project PC.

**--cloud-shading** enables warm clouds and estimates the sunlight they reflect from the local liquid water path. It assumes 10 µm droplets and uses optical depth `τ = 3h/(2r)`, where `h` is liquid water equivalent and `r` is droplet radius. The fraction `8/(8 + τ)` reaches the surface heat model. Lower shortwave heating changes subsequent evaporation through soil temperature and the existing vapor deficit rule. The heat ledger records the energy absorbed at the surface, and the budget CSV reports reflected energy separately. Cloud infrared effects, droplet-size changes and light-dependent ecology remain further work. [Cloud optical depth and albedo model](https://ntrs.nasa.gov/api/citations/20140009177/downloads/20140009177.pdf?attachment=true)

```powershell
& $engine new runs\shaded-clouds.genesis --cloud-shading --seasons --ticks 12000
& $engine inspect runs\shaded-clouds.genesis --csv | Set-Content runs\shaded-clouds-cells.csv
& $engine inspect runs\shaded-clouds.genesis --budget | Set-Content runs\shaded-clouds-budget.csv
```

The seed-42 day-400 snapshot transmitted 5.26% of sunlight on average and had a mean surface temperature of 282.67 K, compared with 288.97 K in the warm-cloud run. Over the next simulated day all upper rain evaporated before reaching the ground, surface evaporation was zero, and the upstream sample was dry. Persistent cloud and the resulting weak surface water cycle limit this experimental climate. The largest cloud-water ledger residual was below 10⁻¹³ m³ per tile, the day-125 checkpoint replay matched byte-for-byte, and the last run segment averaged 8.19% total CPU with 11.96 MiB peak working memory.

**--cloud-infrared** enables cloud shading and adds longwave exchange through a single cloud layer. Liquid water path sets the cloud's emissivity using a provisional effective coefficient of 0.15 m²/g. The layer transmits and absorbs infrared from both directions, and emits according to its temperature. The surface absorbs and emits infrared with its existing emissivity. The heat ledger counts the net sky boundary flux once, including the cloud's change in heat. Clear-sky infrared still uses the prescribed background flux and optional CO₂ adjustment. [Broadband cloud emissivity parameterization](https://www.mri-jma.go.jp/Publish/Technical/DATA/VOL_42/42_047.pdf)

```powershell
& $engine new runs\cloud-infrared.genesis --cloud-infrared --seasons --ticks 12000
& $engine inspect runs\cloud-infrared.genesis --budget | Set-Content runs\cloud-infrared-budget.csv
```

In the budget, `cloud_net_longwave_j` is positive when the cloud gains infrared energy and `sky_net_longwave_j` is positive when the column gains infrared energy across its upper boundary.

In the seed-42 day-400 comparison, adding cloud infrared exchange raised the mean surface temperature from 282.67 K to 284.67 K. About 130 m³ of rain reached the ground over the following day, compared with zero in the cloud-shading run. All tiles still held cloud water and the sampled upstream river remained dry. The day-125 split and uninterrupted checkpoints matched byte-for-byte. The last run segment averaged 8.23% total CPU and peaked at 11.95 MiB of working memory.

**--regional-air** enables full cloud radiation and mixes the upper-air columns along the eastern coast with a finite exterior reservoir. Vapor, liquid droplets and sensible heat move down their local concentration or temperature gradients. The exterior starts at half saturation and has the heat capacity and volume of 64 watershed upper layers. Each boundary column exchanges 8% of its difference per tick. The regional temperature and moisture evolve, and the region's mist can condense or evaporate. Its water and heat are included in the combined closed budgets. This tests a local diffusion boundary with a well-mixed exterior. Regional winds, lower-air exchange and exterior precipitation remain open. [Dry-air mixing observations](https://archive.eol.ucar.edu/projects/cupido/documents/CuPIDO_SOD.html)

Use **--regional-air-humidity-percent N** at founding to compare drier and moister exterior air on the same terrain seed. It enables regional air and accepts whole percentages from 0 to 100. The exterior vapor, cloud water, and heat then evolve and are saved with the world.

```powershell
& $engine new runs\regional-air.genesis --regional-air --seasons --ticks 12000
& $engine inspect runs\regional-air.genesis --budget | Set-Content runs\regional-air-budget.csv
```

The `regional_vapor_m3`, `regional_cloud_m3`, and `regional_sensible_j` columns show signed transfers into the watershed from the exterior.

At day 400 in the seed-42 trial, all 40 eastern boundary columns were clear while the other 2,520 cells still held cloud water. Over the next day the reservoir gained 3,870.393 m³ of water, matching the net export from the watershed within the reporting precision. About 8 m³ of rain reached the ground compared with 130 m³ with the closed atmospheric boundary. The upstream river sample remained dry. The day-125 split and continuous saves matched byte-for-byte. The final segment averaged 8.24% total CPU and peaked at 11.97 MiB of working memory.

## Checkpoints and inspection

Only one writer can own a checkpoint. Each save writes and flushes a separate same-directory file before replacing the published checkpoint. On Windows, a short-lived file sharing conflict is retried while the last checkpoint stays published. Readers can open the published file without owning the writer lock. The save includes water and salt inventories, transfer totals, life state, IDs and random state. Topology is reconstructed from the format version. Current support is for replay on the same engine version and build environment. Use **fork <source-checkpoint> <new-checkpoint>** to copy a published snapshot and continue it separately. Genesis requires a new destination for forks and newly founded worlds.

The water map shows wet cells and founding geography. The **--basins** CSV finds depressions in the current terrain and reports spill elevations, storage capacity, wet area, and water volume. The appended spill and coast coordinates trace one path from the basin floor whose highest point is as low as possible. If paths tie, the same snapshot consistently selects one. These coordinates describe drainage geometry. Actual discharge depends on local water levels and routing. [Barnes, Lehman and Mulla priority-flood method](https://rbarnes.org/sci/2014_barnes_depressions_published.pdf)

Use **--basin-changes** to compare two compatible watershed snapshots by the cells each depression occupies. The earlier tick comes first. Equal ticks are useful for comparing branches.

```powershell
& $engine inspect runs\earlier.genesis --basin-changes runs\later.genesis | Set-Content runs\basin-changes.csv
```

Use **--wet-path-series TICKS STEP START_X START_Y END_X END_Y** to check whether two cells stay connected during a replay. A wet path follows neighboring cells that share an edge and hold at least 15 mm of surface water. A freshwater path also requires every cell on the route to stay below 0.5 kg/m³ of salt. The CSV records whether each path exists and how many cells it can reach from the starting point. Use `--flow-series` to measure discharge through a section.

Use **--fresh-route START_X START_Y END_X END_Y** to inspect a single saved tick. It traces the edge-connected freshwater route whose shallowest cell is as deep as possible. Each route cell reports depth, salinity, whether it ties for shallowest, and whether it meets the 15 mm wet-path threshold. The command can trace thinner water to locate a bottleneck. A dry or saline break that rules out every freshwater route leaves only the CSV header.

```powershell
& $engine inspect runs\first.genesis --wet-path-series 960 24 0 20 63 20 | Set-Content runs\river-connection.csv
```

The CSV lists one row per overlapping basin pair, plus rows for depressions that appeared or disappeared without overlap. A split or merge can repeat the same endpoint on multiple rows. The overlap area belongs to the pair, while capacity, wet area, and water volume describe the whole endpoint basin. A basin is classed as wet when at least one member cell has 15 mm of surface water. The report compares snapshots, so a disappearance or dry endpoint leaves the timing and cause open. Use intermediate checkpoints and water budgets to investigate.

Between days 125 and 400 of the seed-42 regional-air run, the main lake's surface water fell from 3.76 million to 1.87 million m³. Both snapshots reported the same 0.92 km² basin footprint and the spill point at cell (30, 20).

The salt, cave, and life maps show surface salinity, cave fill and pressurization, and the population by inherited salinity preference. Use **--map terrain** for elevation change since founding and **--map plants**, **--map heat**, **--map ice**, or **--map snow** for their corresponding fields. The per-cell CSV supplies the numeric values. The **--budget** CSV advances a private copy of the snapshot for one day and reports local water and salt transfers and balance errors. **--events [DAYS]** replays births, deaths, and parental traits over an interval that defaults to one day. **--life-series TICKS STEP** samples cumulative counts, living two-parent offspring, the leading generation, and trait averages. Both commands leave the source checkpoint intact.

Use **--spring-series TICKS STEP** to replay the buried cave connection to the lower river. The CSV separates water discharged from the cave and water flowing back, with the salt and nutrients each direction carries. Each row shows the river outlet's depth and salinity at the end of the interval. The first row shows the starting state with zero interval transfers. The command leaves the source checkpoint intact.

Use **--ground-series DAYS [MIN_X MIN_Y MAX_X MAX_Y]** for one groundwater budget per day over the whole map or an inclusive rectangular area. It reports precipitation reaching the ground as water equivalent before snow partition, precipitation leaving the cloud layer, and evaporation from falling rain and the surface. Groundwater amounts include water, salt, and nutrients. Infiltration and bank recharge add to the groundwater store. Vertical seepage, bank discharge, and water removed by slope failure subtract from it. Positive net transfers from caves, adjacent aquifers, or vegetation add to the store. A negative net transfer leaves the store. The lateral term includes solute mixing across aquifer faces. Rain and evaporation are surface and atmospheric measurements, while the groundwater balance is calculated from the groundwater terms. The replay leaves the source checkpoint intact.

```powershell
& $engine inspect $world --spring-series 960 96 | Set-Content runs\spring-series.csv
& $engine inspect $world --ground-series 14 8 12 12 17 | Set-Content runs\upper-groundwater.csv
```

Export an interactive map of a saved tick with `& $engine inspect $world --html runs/watershed.html`, then open the HTML file in a browser. Point at a cell or use the arrow keys to see its elevation, water depth, salinity, cave water, and resident's inherited salinity preference where applicable. The report is self-contained, reads only the saved checkpoint, and requires a new output file.

Run the Windows process-level verification after building the release.

```powershell
.\scripts\verify-windows.ps1
```

The script keeps its run logs and final snapshot under **runs**. It compares uninterrupted and split saves by SHA-256, changes CPU cap on resume, checks the memory pause branch, exercises the three CPU modes on a live worker, tests concurrent inspection, watcher closure, interruption recovery and writer exclusion, and runs a longer watershed simulation.

Run `./scripts/package-windows.ps1` after verification to put the executable, the binary quick start, and the project license into a ZIP. The script writes the ZIP and its SHA-256 checksum to a new folder under `runs`.

Run `./scripts/verify-package-windows.ps1 -Archive <path-to-zip>` to check the SHA-256 file, inspect the package contents, and run the Windows suite on a fresh extraction with only Windows system folders on the PATH. Use `-ExpectedVersion 1.0.1` to check the executable's release version. The verifier records the version, archive hash, and results under `runs`. This tests portability on the host running the audit.

## Report a simulation result

Include your Windows version, the engine version or commit, the command and seed, and the tick where you observed the behavior. For an unexpected physical result, include the relevant `inspect` output, such as the water budget, a map, or the per-cell CSV. For a replay mismatch, include the split tick and the continuous and resumed checkpoint hashes.


## Benchmark on the project PC

Windows on the Intel Core i5-10400 with 12 logical processors and an installed AMD Radeon RX 9060 XT. The runner was headless throughout. The executable imports no GPU or graphics runtime.

| Run | Observed result |
| --- | --- |
| Seed 42, 600,000 ticks at the 10% Busy target | 120.35 s, 4,985 ticks/s, 8.16% average total CPU, 7.83 MiB peak working set, 3.73 MiB final private commit |
| Continued seed 42 from tick 600,000 to 2,000,000 | 255.29 s, 5,484 ticks/s, 8.27% average total CPU, 7.81 MiB peak working set. Upstream water persisted and the lake center remained 7.18 m deep. |
| Final lake center and coast near the river mouth | 7.18 m lake depth, 0.0000014 kg/m³ lake salinity, 33.25 kg/m³ coast salinity |
| Final material drift relative to founding inventories | +0.00000062 m³ water and −0.00001455 kg salt |
| Test population after 6,250 simulated days | 227 living organisms, 34,728 births, 8,258 mutated offspring, highest living generation 24 |
| Two-thread routing experiment at the 50% ceiling | 4,067 ticks/s compared with 5,150 ticks/s for the single-threaded workspace build. Four checkpoint hashes matched. The workspace build uses one thread for the watershed. |
| Matching 24,000-tick runs pinned to the same logical CPU | 4.96 s alone, 9.07 s with a competing task, identical checkpoint SHA-256 |
| Seed 0, 42, 99 and a lifeless control at tick 120,000 | All 2,560 physical state rows matched across the exported measurements. The seeded runs produced different genealogy statistics. |
| Per-cell budget from tick 600,000 through 600,096 | Maximum local balance error across all 2,560 cells and four stores was 1.35 × 10⁻⁹ m³ of water and 5.68 × 10⁻⁸ kg of salt. |
| Experimental nutrient cycle at tick 120,000 | 27,604.64 kg in the domain and 262.98 kg in living tissue. Global drift approximately 1.6 × 10⁻⁹ kg. Checkpoint replay matched. |
| Sediment and nutrient run at tick 240,000 | 2.36 cm maximum absolute elevation change. About 25,694 m³ of sediment entrained and 2,093 m³ deposited in the closed domain. 8.30% average CPU and 8.11 MiB peak working set. |
| Combined air, sediment and nutrient run at tick 120,000 | Dry CO₂ shifted from 500 to 499.9383 ppm through water exchange. 8.29% average total CPU and 9.73 MiB peak working set. |
| Seed 0 with evolving terrain and faults through tick 1,070,000 | One rupture at tick 1,043,136. Maximum rock offset 2.53 cm. The split across the event matched the continuous SHA-256. The first run averaged 8.16% total CPU and peaked at 8.25 MiB. |
| Live resource controls | Manual 10% and 50% changes, Auto responding to competing CPU work, one-writer enforcement, concurrent reads, and pause/resume verified |

The benchmark measures the current prototype. Resource use and throughput will change with world size, physical detail, or a larger population. The closed shelf keeps the accounting boundary measurable.

## Model boundaries

The reference model uses fixed terrain and a single prevailing wind. Surface routing uses hydraulic head, groundwater uses a Darcy-style transfer, and rain uses a parameterized vapor balance. The transport rates, habitat rules and reference light curve are prototype values. The optional tidal boundary adds a single well-mixed offshore reservoir. The heat model supplies local temperature and surface energy feedback on evaporation. Experimental wind modes range from temperature-driven vapor drift to coarse prognostic lower-air momentum. Vertical momentum and cold-cloud microphysics remain future work.

Life is an experiment in inheritance and resource-dependent reproduction. The model includes space, local light and salinity. The optional nutrient cycle tracks a single abstract material. Tissue mechanics, neural dynamics, trophic interactions and persistent ancestry of extinct agents remain future work. The native Bevy viewer reads saved snapshots independently of the runner.


An isolated temperature experiment tested explicit heat exchange and a circulating atmosphere. The two-layer circulation removed the overheating observed with a single wind boundary. Keeping the upstream river wet over long runs remains its acceptance criterion.
