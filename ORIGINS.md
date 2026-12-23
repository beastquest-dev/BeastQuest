# Where this source comes from

BeastQuest is a modified version of two projects. It is not made or endorsed by their authors.

- Grimlite Ri: Copyright © 2026 Grimlite Ri contributors.
- Ruffle: Copyright © 2018-2026 Ruffle LLC and Ruffle contributors.
- Changes: Copyright © 2026 BeastQuest contributors.

| Part | Taken from | At commit | Licence |
|---|---|---|---|
| Everything outside `ruffle/` | [Froztt13/Grimlite-Ri](https://github.com/Froztt13/Grimlite-Ri) | `a61f3480167d` (2026-12-20) | GPL-3.0-or-later, see `LICENSE` |
| `ruffle/` | [Froztt13/ruffle-aqw](https://github.com/Froztt13/ruffle-aqw), a fork of [ruffle-rs/ruffle](https://github.com/ruffle-rs/ruffle) | `dc07e019b884` (2026-12-20) | MIT or Apache-2.0, see `ruffle/LICENSE.md` |

Both were changed for BeastQuest from 20 December 2026 on. This copy leaves out what the Mac
app is not built from: code and packages for other systems, Ruffle's browser and desktop
players, picture exporter and test movies, and pictures the build does not use. Other parts and
their notices are in `THIRD-PARTY-NOTICES.md`.

## Bot files

This copy and the app built from it contain no bot files. The app's Get scripts window downloads
them from their own repositories when you ask, and shows each one's link and licence first.
`docs/BUNDLED-BOTS.md` says more.
