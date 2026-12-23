# BeastQuest

An AdventureQuest Worlds client for Apple silicon Macs. It runs the game on [Ruffle](https://ruffle.rs), so no Adobe Flash Player is needed, and adds scripts, account tabs and performance controls. macOS only.

> [!WARNING]
> **Artix Entertainment bans botting.** Running scripts or automation with BeastQuest can get your account suspended or permanently banned. You use it at your own risk. BeastQuest is not made or endorsed by Artix Entertainment.

BeastQuest is a modified version of [Grimlite Ri](https://github.com/Froztt13/Grimlite-Ri) by Froztt13 and contributors, changed since December 2026. It is free software under the [GNU GPL, version 3 or later](LICENSE).

## Install

1. Download `BeastQuest-<version>-arm64.dmg` from [Releases](https://github.com/beastquest-dev/BeastQuest/releases).
2. Open it and drag **BeastQuest** onto **Applications**.
3. Open BeastQuest. macOS blocks it, because it is not signed with an Apple developer certificate. Go to **System Settings > Privacy & Security** and click **Open Anyway**.

Checksums, updates and building from source are in [docs/INSTALL.md](docs/INSTALL.md).

## Minimum Mac

| | |
|---|---|
| Processor | Apple silicon (M1 or newer). Intel Macs are not supported. |
| Memory | 8 GB |
| macOS | 11 or newer (the version the app is built for). Tested only on macOS 27. |

These are estimates: nobody has tested BeastQuest on an M1 with 8 GB.

Measured on the maintainers' Mac:

- Memory with one account in game: about 1 GB, peaking around 1.3 GB (measured on a much faster Mac)
- Memory for each extra account tab: not measured with a second account logged in
- App size on disk: about 50 MB
- Cache and data after playing: about 130 MB, most of it downloaded scripts and game cache

## What it does

- Several accounts at once, one per tab.
- `.gbot` scripts. **BeastQuest comes with no bots or scripts.** In Farm, press **Search all**, then **Download the script library**, to pick public repositories by other players; each shows its link and licence, and nothing downloads until you press it. They are kept in `Documents/BeastQuest/Scripts`. **Scripts run without asking, and they can buy, sell, trade and bank.** Open a script's preview first if you want to see its steps.
- Lua plugins ([docs/PLUGINS.md](docs/PLUGINS.md)). Load only ones you trust.
- **Maid Remake**: a Follower that follows the player you name in Who to follow and supports them in fights. It takes party invitations and the commands `.tp`, `.join`, `.acc`, `.turnin`, `.target` and `.stop` only while it runs and only from that player.
- A performance page: frame rate, render scale, lag killer and memory limits.
- A SOCKS5 proxy setting.
- Optional control by an AI agent through `beastquest-cli`, off by default ([docs/CONTROL-PROTOCOL.md](docs/CONTROL-PROTOCOL.md)).
- C# (Skua) scripts. The app carries the helper that runs them, so there is nothing else to install. They run with no network access, inside macOS's sandbox.

[docs/SECURITY.md](docs/SECURITY.md) says what the app can and cannot reach on your Mac.

## Report a problem

In BeastQuest, open **Settings > Report a problem** (also in **About**), read the report it makes, and press **Copy report and open GitHub**.
Then paste it into the new issue and say what went wrong. You need a GitHub account; the app sends nothing itself.

## Credits

[Grimlite Ri](https://github.com/Froztt13/Grimlite-Ri), [Grimlite-Li](https://github.com/Froztt13/Grimlite-Li), [Ruffle](https://github.com/ruffle-rs/ruffle), [muktiarafi/ruffle-aqw](https://github.com/muktiarafi/ruffle-aqw) and [egui](https://github.com/emilk/egui). Full notices are in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
