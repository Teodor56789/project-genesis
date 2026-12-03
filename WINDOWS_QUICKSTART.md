# Run Genesis Engine on Windows

Extract the Windows x64 ZIP and open PowerShell in the `genesis-engine` folder. The engine runs in the terminal and saves its world in a checkpoint file. You can run the packaged executable directly.

```powershell
$world = 'watershed-{0}.genesis' -f [guid]::NewGuid().ToString('N')
.\genesis-engine.exe new $world --seed 42 --ticks 12000
.\genesis-engine.exe inspect $world --map
.\genesis-engine.exe inspect $world --map life
```

The first run simulates 125 days on the fixed reference terrain, with the day and night cycle, basic rainfall and runoff, groundwater, a cave spring, and an aquatic test population with inheritance and mutation. The newer terrain, weather and geology experiments are optional. The maps show water depth and the population's inherited salinity preferences.

At day 125 the far upstream cell at (0, 20) has about 14.7 mm of water, so the map marks it below its 15 mm wet threshold. From (5, 20), a route to the freshwater lake meets that threshold the whole way. Compare the two routes if you want to see where water becomes shallow, then advance the same save by one simulation day.

```powershell
.\genesis-engine.exe inspect $world --fresh-route 0 20 24 20
.\genesis-engine.exe inspect $world --fresh-route 5 20 24 20
.\genesis-engine.exe resume $world --ticks 96
```

Keep the checkpoint if you want to continue later. For experimental weather, soil, and tracing commands, see the [Genesis Engine guide](https://github.com/Teodor56789/project-genesis/blob/v1.0.1/docs/ENGINE_GUIDE.md).

To examine the water cycle or stream flow without changing the save, export a CSV from the checkpoint.

```powershell
.\genesis-engine.exe inspect $world --water-series 14 | Set-Content watershed-water.csv
.\genesis-engine.exe inspect $world --flow-series 14 east 50 17 23 | Set-Content river-mouth-flow.csv
```

To explore a saved snapshot in a browser, run `./genesis-engine.exe inspect $world --html "$world.html"` and open the resulting HTML file. Choose a new filename each time you export.

Run `.\genesis-engine.exe --help` for more commands or `.\genesis-engine.exe --version` to identify the installed build. To leave a world running, omit `--ticks` from `resume`. Press Ctrl+C to save and pause it. Use another PowerShell window in the same folder to inspect the latest save while the world runs.
