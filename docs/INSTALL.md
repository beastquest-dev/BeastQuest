# Installing BeastQuest

For Apple silicon Macs. Artix's rules don't allow botting, so there is some risk to your account. Use it at your own discretion.

## From the DMG

1. From [Releases](https://github.com/beastquest-dev/BeastQuest/releases), download `BeastQuest-<version>-arm64.dmg` and `BeastQuest-<version>-arm64.dmg.sha256`.
2. In Terminal, in the folder holding both, run this. It should answer `OK`:

   ```bash
   shasum -a 256 -c BeastQuest-*-arm64.dmg.sha256
   ```

3. Open the DMG and drag **BeastQuest** onto **Applications**.
4. Open BeastQuest from Applications. macOS refuses, because the app is not signed with an Apple developer certificate and is not notarized.
5. Choose Apple menu > **System Settings** > **Privacy & Security**, scroll to **Security**, and click **Open Anyway** beside the line about BeastQuest. Enter your password.

The button stays for about an hour after step 4. [FIRST-OPEN.md](FIRST-OPEN.md) covers what to do if it is missing, and what happens with a new version. Do not turn Gatekeeper off.

## From source

You need:

- Apple's command line tools
- Rust 1.99.1 (`rust-toolchain.toml` pins it for rustup; Homebrew's Rust ignores the pin, and 1.100.1 from Homebrew also builds it)
- Java 17 (Ruffle's build uses it)
- [bun](https://bun.sh) (the build script checks licences and audits the app with it)
- The .NET SDK (a release build makes the C# script helper with it; people given the app need no .NET)

With [Homebrew](https://brew.sh):

```bash
xcode-select --install
brew install rust openjdk@17 dotnet oven-sh/bun/bun
```

Get the source. `ruffle/` is a plain folder in this repository, so there is no submodule to fetch:

```bash
git clone https://github.com/beastquest-dev/BeastQuest.git
cd BeastQuest
```

Build. The folder path must not contain spaces:

```bash
export JAVA_HOME=/opt/homebrew/opt/openjdk@17 PATH=/opt/homebrew/opt/openjdk@17/bin:$PATH
./scripts/build-macos-app.sh --release
```

The app is `target/release/bundle/BeastQuest.app`. The build ends by auditing it, and you can run that again:

```bash
bun scripts/audit-release.ts target/release/bundle/BeastQuest.app
```

To run the tests, use `cargo test -p grimlite_bot -p grimlite_egui` and `bun test scripts`. Tests that need files left out of this copy skip themselves and say why.

## After the first start

BeastQuest comes with no bots or scripts. Open **Farm**, press **Search all**, press **Download the script library**, read a source's link and licence, and press **Download**. The download needs internet access to GitHub.

## Minimum Mac

Apple silicon M1, 8 GB of memory, macOS 11 or newer. This is an untested estimate; BeastQuest has been run only on macOS 27. Measured figures are in the [README](../README.md#minimum-mac).
