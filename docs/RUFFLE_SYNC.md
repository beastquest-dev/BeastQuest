# Syncing the `ruffle/` Fork Directly with Upstream `ruffle-rs/ruffle`

Grimlite Ri uses our own fork ([`Froztt13/ruffle-aqw`](https://github.com/Froztt13/ruffle-aqw), branch `aqw`) as the `ruffle/` git submodule, decoupled from `muktiarafi/ruffle-aqw`.

## Remote Layout (inside `ruffle/`)

```sh
git -C ruffle remote -v
# origin           https://github.com/Froztt13/ruffle-aqw.git
# ruffle-upstream  https://github.com/ruffle-rs/ruffle.git
# mugetsu          https://github.com/muktiarafi/ruffle-aqw.git (optional historical ref)
```

If setting up a fresh clone:

```sh
git -C ruffle remote add ruffle-upstream https://github.com/ruffle-rs/ruffle.git
```

## Repeatable Sync Workflow

1. **Fetch upstream tags** (shallow depth is enough when syncing monthly/biweekly):
   ```sh
   git -C ruffle fetch ruffle-upstream master --tags --depth=500
   ```
2. **Audit upstream dependency & MSRV bumps before merging**:
   ```sh
   BASE=$(git -C ruffle merge-base HEAD <target-tag>)
   git -C ruffle diff "$BASE..<target-tag>" -- Cargo.toml
   ```
   Check for:
   - `rust-version`: Compare against root `rust-toolchain.toml` and `.github/workflows/build.yml`.
   - `wgpu` / `naga`: Compare against `ruffle/patches/wgpu-core` and `ruffle/patches/wgpu-hal`.
   - `egui` / `egui-wgpu`: Compare against `ruffle/patches/egui-wgpu`, `egui_ui/`, and `headless/` (`eframe`).
   - `gc-arena`, `lyon_path`, `lyon_algorithms`, `vello_cpu`: Compare against `ruffle/patches/*`.
3. **Merge on an integration branch** (never rebase published `aqw` history):
   ```sh
   git -C ruffle checkout -b sync/upstream-YYYY-MM-DD
   git -C ruffle merge <target-tag> --no-commit
   ```
   - Resolve conflicts while preserving AQW optimizations (`swf/src/shapes/read.rs` lazy font/shape parsing, `staging_write` OOM guards, `set_forgiving_removal`, `evict_unused_shapes`, `render_thread`, `PresentThread`, `aqw_trim_memory`, `DeviceType::Cpu` budgets, disk-backed Vulkan `PipelineCache`, and `ruffle_render_software` `vello_cpu` + `StripCache` + dirty-rect partial redraw).
   - Keep `[workspace.dependencies]` in root `Cargo.toml` aligned with `ruffle/Cargo.toml`.
4. **Verify both `ruffle/` and the root workspace**:
   ```sh
   cargo test --manifest-path ruffle/Cargo.toml -p swf -p ruffle_render_wgpu -p ruffle_render_software -p ruffle_core --lib -- --test-threads=4
   cargo test -p grimlite-ri --no-default-features --features software_video,external_video,lzma,jpegxr,fontconfig-dlopen
   cargo test -p grimlite_bot
   cargo test -p grimlite-headless
   cargo check -p grimlite_egui
   ```
5. **Fast-forward `aqw` and record the submodule pointer** in Grimlite Ri:
   ```sh
   git -C ruffle checkout aqw
   git -C ruffle merge --ff-only sync/upstream-YYYY-MM-DD
   git -C ruffle branch -d sync/upstream-YYYY-MM-DD
   ```
