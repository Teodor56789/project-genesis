# Project Genesis

Project Genesis is an open-source Rust simulation of an evolving world. The first map covers a 6.4 × 4.0 km river system with a freshwater lake, a saltwater coast, groundwater, and a cave spring. Water, terrain, atmosphere, and life change through local rules.

## Try the Windows demo

Download the [Windows x64 ZIP](https://github.com/Teodor56789/project-genesis/releases/latest/download/genesis-engine-windows.zip) and extract it. The [Windows quick start](WINDOWS_QUICKSTART.md) shows how to simulate 125 days in the terminal, inspect the results, and resume the same saved world.

## What the engine does

- Simulates day and night, rainfall, runoff, groundwater, and the movement of dissolved salt.
- Tracks a small aquatic population whose traits pass to offspring and can mutate.
- Saves and forks worlds for reproducible experiments with the same engine build and environment. You can inspect maps, export CSVs, or generate an interactive HTML snapshot.
- Runs in the background on Windows with configurable CPU limits and saves before pausing at its memory budget.

The [native 3D viewer](docs/ENGINE_GUIDE.md#native-viewer-prototype) is a separate Bevy prototype you can build from source. It reads saved snapshots while the engine runs independently. The [roadmap](WORLD_DYNAMICS.md#engine-goals-and-remaining-work) tracks the work toward a planet-scale simulation and a desktop game.

## Build from source

Install Rust 1.89 or newer and a linker for your toolchain. The headless engine builds offline without external Rust crates.

```sh
cargo build --release --locked --offline
cargo test --release --locked --offline
```

The [engine guide](docs/ENGINE_GUIDE.md) covers the Windows GNU toolchain, viewer controls, experimental model flags, reproducible runs, and benchmarks. The [changelog](CHANGELOG.md) records what shipped in 1.0.0 and what is experimental on the main branch.

## Report an issue

Use [GitHub Issues](https://github.com/Teodor56789/project-genesis/issues) and include the engine version, command, seed, and tick where you saw the problem. See the [reporting guide](docs/ENGINE_GUIDE.md#report-a-simulation-result) for replay mismatches and physical model results.

Project Genesis is available under the [MIT License](LICENSE).
