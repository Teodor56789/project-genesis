# Genesis Engine changelog

## 1.0.2

This release connects the experimental vegetation model to shallow liquid soil and extends the water tracing commands to vegetated worlds. Existing checkpoints remain readable. Checkpoints created with shallow-root uptake require a reader that supports the new mode.

- Experimental `--soil-root-uptake` lets the canopy use water and nutrients from the shallow liquid soil store.
- Snowmelt and precipitation traces work in vegetated worlds and report tagged transpiration and water retained in net organic production.

## 1.0.1

This release adds experimental snow, soil recharge, precipitation transport and viewer observations. Existing checkpoints remain readable. Saves using the new modes require an updated reader. The Windows ZIP contains the headless engine, and the native viewer is available separately as source.

- The native viewer adds textured terrain and rock strata, canopy-based trees, animated water, visible surface ice, and blue fill lighting for night snapshots.
- Shorelines blend into the shallows and show animated foam. Exposed rock bands follow irregular layers.
- Click the world in the viewer to inspect the selected cell. Use a screenshot command to capture a saved scene.
- Experimental `--shared-channel-flow` limits combined supply and receiving capacity at inland inset branches and confluences. Checkpoints created with this mode require an updated reader.
- Experimental `--channel-width-m` varies upstream inset width for controlled comparisons of storage and flow. Nonstandard widths persist across save and resume.
- Experimental `--snowpack` stores cold precipitation as snow water equivalent, reflects more sunlight, and supplies meltwater. Inspect the pack from the terminal or the native viewer.
- Experimental `--paired-reproduction` models local partner encounters, two-parent inheritance, and an inherited reproductive drive. The inspector exposes both parent IDs.
- The life inspector can replay multiple days of birth and death events and sample cumulative population and trait history.
- The spring inspector reports discharge and backflow separately, including the salt and nutrients each direction carries.
- Daily groundwater reports separate infiltration, bank exchange, lateral drainage, cave exchange, and vegetation transfers in a selected area.
- Experimental `--soil-recharge` stores infiltration in shallow soil and delays its release into the aquifer. Water, salt, nutrients, dissolved gases, and carbonate solutes travel together. The inspector and native viewer expose the new store.
- Experimental `--snow-insulation` reduces heat exchange between the modeled surface and the soil below it. The daily groundwater report shows snow gains and losses alongside recharge and subsoil temperature.
- Experimental `--falling-snow` tracks snow formation, melting, and sublimation between clouds and the ground. Daily budgets report each transfer and how much snow reaches the surface.
- Experimental `--finite-snow-flight` limits melting and sublimation during descent and keeps snow still aloft in the next checkpoint. Daily budgets reconcile the in-flight store.
- Experimental `--frozen-soil` freezes shallow pore water and slows water exchange through ice-filled soil. Daily budgets and the native cell inspector expose pore ice.
- The `--snowmelt-series` inspector follows water from an existing snowpack through runoff, ice, soil, groundwater, and caves during a read-only replay.
- Snowmelt reports count first groundwater arrival once per volume of tagged water, with a separate breakdown for arrival through shallow soil.
- The `--precipitation-trace-series` inspector traces rain, snow, or both from upper-air arrivals in a selected area and tick window.
- `--observe-precipitation` saves each cell's latest rain and snow arrivals. The native viewer can show the measured precipitation on the surface map.
- Experimental `--snow-wind-drift` moves snow still in flight with the modeled wind and reports its net horizontal transfer.
- Experimental `--rain-wind-drift` moves liquid precipitation downwind before it lands. Storm traces and viewer observations use the destination cells.
- `--rain-drop-diameter-um` varies representative raindrop size for evaporation and drift experiments and saves the choice with the world.
- Experimental `--rain-drop-spectrum` tracks three liquid drop sizes with shared vapor exchange and size-dependent descent and drift.

## 1.0.0

The first headless release includes a 6.4 × 4.0 km demonstration with a river, freshwater lake, coastal shelf, permeable ground and an underground cave system. The reference run advances in 15-minute simulation ticks with day and night, a basic water cycle, salinity, and an aquatic test population with inheritance and mutation.

- Create, resume, pause, inspect and fork saved worlds. The Windows runner supports Busy, Idle and Auto CPU profiles and can checkpoint and pause at its configured memory budget.
- Inspect maps, material budgets, daily transfers in a selected area, river discharge, freshwater connections and the living population. Export a self-contained HTML snapshot from an existing save.
- Enable experimental terrain change, atmosphere, groundwater, narrow upstream channels, tides, vegetation, ice, geology and cave chemistry when founding a world. Each model's assumptions and current verification are described in the [engine roadmap](WORLD_DYNAMICS.md).
- Run the [Windows quick start](WINDOWS_QUICKSTART.md) from a portable engine ZIP. The reference run exercises 125 simulated days, inspection and save/resume.

The Windows x64 package includes the terminal engine. The native viewer remains a development prototype. Upstream flow varies across terrain, aquifer and weather settings. Reproducible save replay is tested with the same build and environment. The established planet-scale and desktop game goals remain on the [roadmap](WORLD_DYNAMICS.md#engine-goals-and-remaining-work).
