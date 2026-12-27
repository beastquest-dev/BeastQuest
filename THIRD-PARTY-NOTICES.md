# Third-Party Licenses & Notices

**BeastQuest** is a modified version of [Grimlite Ri](https://github.com/Froztt13/Grimlite-Ri), changed by the BeastQuest contributors since December 2026, and is licensed under the same GPL-3.0-or-later. The notices below that name Grimlite Ri describe the project it is built on and also apply to BeastQuest. Changes made by the BeastQuest contributors are named as such.

**Grimlite Ri** is licensed under the **GNU General Public License v3.0 or later (`GPL-3.0-or-later`)** (see [`LICENSE`](LICENSE)).

BeastQuest incorporates and links third-party open-source software whose original copyrights, license texts, and modification notices are preserved below. This file covers the main parts and what was changed in them. In the macOS app it is in `Contents/Resources/licenses/`, next to:

- `THIRD-PARTY-LICENSES.txt`: the full list, made from the build itself. Every Rust package compiled into the app, and every .NET file and library in the C# script helper, with its license text.
- `LICENSE` (GPL-3.0), `RUFFLE-LICENSE.md` (MIT, Apache-2.0 and Ruffle's own attributions) and `OpenH264-license.txt`.
- `SOURCE.txt`: where to get the source this app was built from.

---

## Core Runtime & Rendering Components

### Ruffle (Modified Fork: `Froztt13/ruffle-aqw`)
- **Upstream**: https://github.com/ruffle-rs/ruffle
- **License**: Dual-licensed under **MIT** OR **Apache License, Version 2.0**
- **Copyright**: Copyright © 2018–2026 Ruffle LLC and Ruffle contributors
- **Full License Texts**: See `ruffle/LICENSE.md` (bundled as `licenses/RUFFLE-LICENSE.md` in release archives).
- **Notice of Modifications (Apache-2.0 §4(b))**: Grimlite Ri uses a modified fork (`Froztt13/ruffle-aqw`, branch `aqw`) synced from `ruffle-rs/ruffle` with AQW-specific socket capture/injection hooks, memory management improvements, lazy shape/font parsing, native `DeviceType::Cpu` resource caps, disk-backed Vulkan `PipelineCache`, and a multi-threaded `vello_cpu` 2D software renderer (`ruffle/render/software`). The BeastQuest contributors changed it further from December 2026 on, for macOS speed, memory use and privacy.

### Mugetsu (`muktiarafi/ruffle-aqw`)
- **Upstream**: https://github.com/muktiarafi/ruffle-aqw
- **License**: Dual-licensed under **MIT** OR **Apache License, Version 2.0** (derived from Ruffle)
- **Copyright**: Copyright © muktiarafi and contributors
- **Attribution & Notice of Modifications**: Grimlite Ri incorporates and adapts AQW-specific Ruffle performance and compatibility patches from Mugetsu (`render_thread`, `shape_uploads`, `layer_cache`, `evict_unused_shapes`, PowerVR/GLES `wgpu-hal` workarounds, and TCP keepalive) as well as desktop runtime/UI helpers adapted in `app/src/mugetsu.rs`, `app/src/windows.rs`, `app/src/gui/context_menu.rs`, and `app/src/gui/prompt.rs`.

### Vello (`vello_cpu`, `vello_common`)
- **Upstream**: https://github.com/linebender/vello
- **License**: Dual-licensed under **Apache License, Version 2.0** OR **MIT**
- **Copyright**: Copyright © The Vello Authors / Linebender contributors
- **Notice of Modifications (Apache-2.0 §4(b))**: Grimlite Ri applies a local patch to `vello_cpu` under `ruffle/patches/vello_cpu` exposing `RenderContext::fill_cached_strips` for cross-frame sparse-strip caching.

### wgpu (`wgpu`, `wgpu-core`, `wgpu-hal`, `naga`)
- **Upstream**: https://github.com/gfx-rs/wgpu
- **License**: Dual-licensed under **MIT** OR **Apache License, Version 2.0**
- **Copyright**: Copyright © The gfx-rs Developers
- **Notice of Modifications (Apache-2.0 §4(b))**: Grimlite Ri applies local AQW compatibility and memory-management patches to `wgpu-core` and `wgpu-hal` under `ruffle/patches/`. The BeastQuest contributors changed the Metal parts of both in December 2026: on Apple7 and later graphics chips, texture uploads and copies, buffer copies and clears can be drawn in render passes, and copies are counted for the performance log.

### egui (`egui`, `eframe`, `epaint`, `egui-wgpu`, `egui-winit`, `egui_extras`)
- **Upstream**: https://github.com/emilk/egui
- **License**: Dual-licensed under **MIT** OR **Apache License, Version 2.0**
- **Copyright**: Copyright © Emil Ernerfeldt and egui contributors
- **Notice of Modifications (Apache-2.0 §4(b))**: Grimlite Ri applies a local patch to `egui-wgpu` under `ruffle/patches/egui-wgpu`.

### lyon (`lyon_path`, `lyon_algorithms`, `lyon_geom`, `lyon_tessellation`)
- **Upstream**: https://github.com/nical/lyon
- **License**: Dual-licensed under **MIT** OR **Apache License, Version 2.0**
- **Copyright**: Copyright © 2013–2026 Nicolas Silva and contributors
- **Notice of Modifications (Apache-2.0 §4(b))**: Grimlite Ri applies local patches to `lyon_path` and `lyon_algorithms` under `ruffle/patches/`.

### Noto Sans (subset)
- **Upstream**: https://github.com/notofonts/latin-greek-cyrillic
- **License**: **SIL Open Font License 1.1**
- **Copyright**: Copyright 2022 The Noto Project Authors
- **Use**: Ruffle's fallback font, embedded unchanged from Ruffle (`ruffle/core/assets/notosans.subset.ttf.gz`). The full license text is in `licenses/THIRD-PARTY-LICENSES.txt`.

### gc-arena
- **Upstream**: https://github.com/kyren/gc-arena
- **License**: **MIT**
- **Copyright**: Copyright © kyren and contributors
- **Notice of Modifications**: Grimlite Ri applies a local patch to `gc-arena` under `ruffle/patches/gc-arena`.

---

## Bot Engine, Scripting, Audio & System Libraries

### mlua & Lua 5.4
- **Upstream**: https://github.com/mlua-rs/mlua / https://www.lua.org
- **License**: **MIT**
- **Copyright**: Copyright © Aleksandr Orlenko and contributors; Lua Copyright © 1994–2025 Lua.org, PUC-Rio

### mimalloc (`mimalloc` Rust crate / Microsoft mimalloc)
- **Upstream**: https://github.com/microsoft/mimalloc
- **License**: **MIT**
- **Copyright**: Copyright © 2018–2025 Microsoft Corporation, Daan Leijen

### Cisco OpenH264 (Optional External Video Decoder)
- **Upstream**: https://github.com/cisco/openh264
- **License**: **BSD-2-Clause**
- **Copyright**: Copyright © Cisco Systems, Inc.
- **Full License Text**: See `app/assets/OpenH264-license.txt` (bundled as `licenses/OpenH264-license.txt` in release archives).

### .NET runtime and libraries (C# script helper, macOS app)
- **.NET runtime** (https://github.com/dotnet/runtime): **MIT**, Copyright © .NET Foundation and Contributors. Its own third-party notices are in `licenses/THIRD-PARTY-LICENSES.txt`.
- **Microsoft.CodeAnalysis.CSharp** (Roslyn, https://github.com/dotnet/roslyn): **MIT**, Copyright © .NET Foundation and Contributors.
- **CommunityToolkit.Mvvm** (https://github.com/CommunityToolkit/dotnet): **MIT**, Copyright © .NET Foundation and Contributors.
- **Newtonsoft.Json** (https://github.com/JamesNK/Newtonsoft.Json): **MIT**, Copyright © James Newton-King.

### Android Platform, TLS & Audio Libraries
The first item applies to the Android build only, which is not part of the macOS app or its public source.

- **Android Game SDK (`GameActivity`) & `android-activity` / `ndk` / `jni`**: Licensed under **Apache-2.0** (GameActivity) and **MIT OR Apache-2.0** (`android-activity`, `ndk` AAudio bindings, `jni`).
- **`rustls` & `rustls-platform-verifier`**: Dual/tri-licensed under **Apache-2.0 OR ISC OR MIT** (Copyright © rustls contributors), backed by **`ring`** (ISC-style / BoringSSL / OpenSSL license).
- **`symphonia`** (via Ruffle MP3/AAC audio decoders): Licensed under **MPL-2.0** (Copyright © The Project Symphonia Developers).

### Additional Rust Ecosystem Crates
BeastQuest also uses standard open-source Rust crates including `tokio` (MIT), `reqwest` (MIT OR Apache-2.0), `serde` / `serde_json` (MIT OR Apache-2.0), `winit` (Apache-2.0), `cpal` (Apache-2.0), `rayon` (MIT OR Apache-2.0), `image` (MIT OR Apache-2.0), `flate2` (MIT OR Apache-2.0), `zip` (MIT), `sha2` (MIT OR Apache-2.0), `chrono` (MIT OR Apache-2.0), `arboard` (MIT OR Apache-2.0), `bytemuck` (Zlib OR Apache-2.0 OR MIT), `anyhow` / `thiserror` (MIT OR Apache-2.0), `url` (MIT OR Apache-2.0), `rfd` (MIT), `tracing` (MIT), `clap` (MIT OR Apache-2.0), and `parking_lot` (MIT OR Apache-2.0). Full MIT and Apache License 2.0 texts are included in `ruffle/LICENSE.md` (`licenses/RUFFLE-LICENSE.md`). The full list is `licenses/THIRD-PARTY-LICENSES.txt`.

### In the source only
- **ActionScript compiler** (`ruffle/tools/asc/asc.jar`): from Ruffle, **Apache-2.0**, Copyright © The Apache Software Foundation and Adobe Systems Incorporated. It builds Ruffle's Flash classes and is not in the app.

---

## Upstream AQW Tooling Credits

- **Grimlite-Li** (https://github.com/Froztt13/Grimlite-Li) & **grimlite-li-swf** (https://github.com/Froztt13/grimlite-li-swf) — Base bot design, `.gbot` compatibility lineage (Grimoire / Grimlite-Li), and ActionScript 3 host SWF architecture adapted in `host/as3/`.
- **Mugetsu (`muktiarafi/ruffle-aqw`)** (https://github.com/muktiarafi/ruffle-aqw) — AQW Ruffle performance/compatibility patches and desktop graphics/menu helpers (MIT / Apache-2.0).

---

## Other Files in the App

- **Host movie** (`bot/assets/grimlite.swf`, built from `host/as3/`): came through Grimlite Ri, which is under GPL-3.0. Grimlite Ri rebuilt it on `Froztt13/grimlite-li-swf`. We found no licence on that project (checked 20261222). The BeastQuest contributors have changed it since.
- **Alert sound** (`bot/assets/beep.wav`): made by the BeastQuest contributors with `scripts/make-beep.ts`.
- **AIO Beast facts** (`bot/data/aio/classes.json`, `reputations.json` and `reputation-farms.json`): from the [AQW Wiki](http://aqwwiki.wikidot.com/) and its contributors, **[CC BY-SA 3.0](https://creativecommons.org/licenses/by-sa/3.0/)**. Reorganised into short values; each record names its page and the date it was read. These files are shared under the same licence.
- **Quest and item lists, and the offline lookup** (`bot/data/lists.gz`, `bot/data/wiki.gzpack`): facts adapted from the [AQW Wiki](http://aqwwiki.wikidot.com/) and its contributors, **[CC BY-SA 3.0](https://creativecommons.org/licenses/by-sa/3.0/)**, joined with the game's own numbers and spelling, as recorded by the Skua project and in scripts players share. Shared under the same licence. Details: `bot/data/aio/CREDITS.md`.
- **Menu translations** (`app/assets/texts/`): from Ruffle's desktop app, **MIT or Apache-2.0**, with a few files changed for BeastQuest.
- **App icon and window icon**: drawn by the BeastQuest contributors. Grimlite Ri's own menu pictures are used by the Android build only and are not in the macOS app or its public source.
- **Scripts and bots**: none are included. Those you download keep their authors' terms.

---

## Trademarks Disclaimer

*AdventureQuest Worlds* (AQW) and its assets are trademarks and copyrights of **Artix Entertainment, LLC**. BeastQuest, like Grimlite Ri, is an independent, unofficial open-source project and is not affiliated with, endorsed by, or supported by Artix Entertainment, LLC.
