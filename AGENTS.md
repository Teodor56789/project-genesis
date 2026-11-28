# Genesis Engine

Read the current milestone scope in README.md and the longer-term engine design in WORLD_DYNAMICS.md.

Keep world ticks independent of wall time, rendering, host resource policy, and I/O. Keep transfers local and check material inventories when changing any physical rule. Version the checkpoint when changing persisted state or tick semantics. Verify split versus uninterrupted runs after persistence changes.
