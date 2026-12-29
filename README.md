# BeastQuest: AQW bot client for Mac and Linux

A free AdventureQuest Worlds (AQW) bot client for Apple silicon Macs and 64-bit Linux. It runs `.gbot` bots and C# scripts made for Skua, and can let an AI agent such as Claude Code or Codex play when you switch that on. The game runs on [Ruffle](https://ruffle.rs), so no Adobe Flash Player is needed.

> [!NOTE]
> Artix's rules don't allow botting, so there is some risk to your account. Use it at your own discretion. BeastQuest is not made or endorsed by Artix Entertainment.

BeastQuest is a modified version of [Grimlite Ri](https://github.com/Froztt13/Grimlite-Ri) by Froztt13 and contributors, changed since December 2026. It is free software under the [GNU GPL, version 3 or later](LICENSE).

**[Website](https://beastquest-dev.github.io/BeastQuest/)** · **[Download the latest version](https://github.com/beastquest-dev/BeastQuest/releases/latest)** · [See every tool](https://github.com/beastquest-dev/BeastQuest/releases/tag/v1.0.0) · [Join the Discord](https://discord.gg/N6TGezgRjZ)

![Farm, with a list of goals to choose from](https://raw.githubusercontent.com/beastquest-dev/BeastQuest/v1.0.0/docs/images/farm-home.png)

## Install

1. Download `BeastQuest-<version>-arm64.dmg` from [Releases](https://github.com/beastquest-dev/BeastQuest/releases).
2. Open it and drag **BeastQuest** onto **Applications**.
3. Open BeastQuest. macOS blocks it, because it is not signed with an Apple developer certificate. Go to **System Settings > Privacy & Security** and click **Open Anyway**.

Prefer Homebrew? This replaces steps 1 and 2; you still need **Open Anyway** in step 3:

```bash
brew install --cask beastquest-dev/tap/beastquest
```

Checksums, updates and building from source are in [docs/INSTALL.md](docs/INSTALL.md).

### Linux

For Ubuntu 22.04 or newer, Fedora, and similar systems (64-bit Intel and AMD). Download the `.deb`, the `.rpm`, or the AppImage from [Releases](https://github.com/beastquest-dev/BeastQuest/releases), then follow [docs/LINUX.md](docs/LINUX.md). C# scripts there also need the .NET 10 runtime and Linux 6.2 or newer. This is the first Linux version.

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

- **AIO Beast**: pick goals such as a level, gold, a reputation, a class or a story, and it plays them in order ([docs/AIO-BEAST.md](docs/AIO-BEAST.md)).
- **Bot Maker**: type what you want and it makes the bot ([docs/BOT-MAKER.md](docs/BOT-MAKER.md)).
- Several accounts at once, one per tab.
- `.gbot` scripts. **BeastQuest comes with no bots or scripts.** In Farm, press **Search all**, then **Download the script library**, to pick public repositories by other players; each shows its link and licence, and nothing downloads until you press it. They are kept in `Documents/BeastQuest/Scripts`. **Scripts run without asking, and they can buy, sell, trade and bank.** Open a script's preview first if you want to see its steps.
- Lua plugins ([docs/PLUGINS.md](docs/PLUGINS.md)). Load only ones you trust.
- **Maid Remake**: a Follower that follows the player you name in Who to follow and supports them in fights. It takes party invitations and the commands `.tp`, `.join`, `.acc`, `.turnin`, `.target` and `.stop` only while it runs and only from that player.
- A performance page: frame rate, render scale, lag killer and memory limits.
- A SOCKS5 proxy setting.
- Optional control by an AI agent through `beastquest-cli`, off by default ([docs/CONTROL-PROTOCOL.md](docs/CONTROL-PROTOCOL.md)).
- C# (Skua) scripts. The app carries the helper that runs them, so there is nothing else to install. They run with no network access, inside a sandbox.

[docs/SECURITY.md](docs/SECURITY.md) says what the app can and cannot reach on your Mac.

![Beast Sense during a run, with totals and hourly rates](https://raw.githubusercontent.com/beastquest-dev/BeastQuest/v1.0.0/docs/images/beast-sense-running.png)

## Let an AI agent play

BeastQuest has a built-in MCP server, so Claude Code, Codex and other agents can read the game and act in it. It is off until you turn it on.

1. Log in to the game yourself the first time. After that, an agent can log a tab back in, but only on the character it played last.
2. Open **Settings > AI Control** and switch it on.
3. Copy the line for your agent from that page and run it in Terminal.

Then ask for something like "fight the slimes here until I'm level 15". Buying, selling and bank moves need a second switch that resets each launch. The commands are in [docs/CONTROL-PROTOCOL.md](docs/CONTROL-PROTOCOL.md).

![AI Control settings, switched off](https://raw.githubusercontent.com/beastquest-dev/BeastQuest/v1.0.0/docs/images/ai-control.png)

Pictures show sample data, not a real account.

## Common questions

**Can I play AdventureQuest Worlds on a Mac?** Yes. BeastQuest runs AQW as a Mac app on Apple silicon (M1 or newer). You don't need Windows, a virtual machine or Adobe Flash Player.

**Can I run .gbot files on a Mac?** Yes. Open the file in BeastQuest and run it.

**Can I run Skua scripts on a Mac?** Yes, BeastQuest runs C# scripts made for Skua. Not every script finishes yet. If one stops, tell us which one in the [Discord](https://discord.gg/N6TGezgRjZ).

**Does it work on an Intel Mac, Windows or Linux?** Linux yes, on 64-bit Intel and AMD computers. Intel Macs and Windows, not today.

**Can Claude Code, Codex or another AI agent control it?** Yes, through its MCP server, once you switch AI Control on. It is off by default.

## Report a problem

1. Join the **[BeastQuest Discord](https://discord.gg/N6TGezgRjZ)** and open **#bug-reports**.
2. In BeastQuest, open **Settings > Report a problem** and press **Yes, make the report**. Read it, then press **Copy report and open Discord**.
3. Paste it into **#bug-reports** and take out any names before you send it. Say what you did and what went wrong. The report always fits in one message; if the list of errors is long, the oldest are left out and the report says how many.

Prefer GitHub? Press **Open GitHub instead**. It copies the same report; paste it into the issue that opens. The app sends nothing by itself.

## Credits

[Grimlite Ri](https://github.com/Froztt13/Grimlite-Ri), [Grimlite-Li](https://github.com/Froztt13/Grimlite-Li), [Ruffle](https://github.com/ruffle-rs/ruffle), [muktiarafi/ruffle-aqw](https://github.com/muktiarafi/ruffle-aqw) and [egui](https://github.com/emilk/egui). Full notices are in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
