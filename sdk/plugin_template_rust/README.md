# Plugin template (Rust)

Copy this directory to start a new plugin.

1. Rename `my_plugin` in the three files that mention it: `Cargo.toml`, `meta.json`, `src/lib.rs`.
2. Edit `meta.json` - description, icon, capabilities, prerequisites, and `linear_memory_kb` (see [Choosing `linear_memory_kb`](../../docs/manifest_schema.md#choosing-linear_memory_kb)). Keep the hidden `.cargo/config.toml`: it links the 32 KiB stack the value assumes.
3. Implement the lifecycle exports in `src/lib.rs`.
4. Build and install: see [Getting Started](../../docs/getting_started.md).
