# BeastQuest on Linux

For 64-bit Intel and AMD computers (x86-64) with Ubuntu 22.04 or newer, or another Linux of the same age or newer. You need a graphical desktop; GNOME and KDE are supported, on Wayland and on X11.

## What you need

- Glibc 2.35 or newer and OpenSSL 3, which Ubuntu 22.04 and everything newer has.
- A graphics driver with Vulkan. On Ubuntu that is `mesa-vulkan-drivers`, or your card's own driver.
- A password keyring (GNOME Keyring or KDE Wallet) if you want Discord alerts. Most desktops have one.

## Install

There are three packages. All hold the same program.

The `.deb`, for Ubuntu, Debian, Mint and Pop!_OS. It adds BeastQuest to your applications menu and `beastquest-cli` to the terminal:

```bash
sha256sum -c beastquest_*_amd64.deb.sha256
sudo apt install ./beastquest_*_amd64.deb
```

`sudo apt remove beastquest` takes it off again. Your accounts and settings stay.

The `.rpm`, for Fedora, RHEL/Rocky/Alma and openSUSE. It adds BeastQuest to your applications menu and `beastquest-cli` to the terminal:

```bash
sha256sum -c beastquest-*.x86_64.rpm.sha256
sudo dnf install ./beastquest-*.x86_64.rpm
```

`sudo dnf remove beastquest` takes it off again. Your accounts and settings stay.

The AppImage, for any other Linux. It is one file and needs no installing:

```bash
sha256sum -c BeastQuest-*-x86_64.AppImage.sha256
chmod +x BeastQuest-*-x86_64.AppImage
./BeastQuest-*-x86_64.AppImage
```

A desktop system normally has every library it needs. If it closes at once and names a missing library, install these (Ubuntu names; the `.deb` brings them in by itself):

```bash
sudo apt install libfontconfig1 libx11-6 libx11-xcb1 libxcursor1 libxi6 libxkbcommon0 libxkbcommon-x11-0 libwayland-client0 libvulkan1
```

The windows for choosing a file come from your desktop (`xdg-desktop-portal`). On a bare window manager without it, install `zenity`.

If it says FUSE is missing, install your system's `fuse3` package, or start it with `--appimage-extract-and-run`.

For the command line tool, give the AppImage a second name and run that:

```bash
ln -s "$PWD"/BeastQuest-*-x86_64.AppImage ~/.local/bin/beastquest-cli
beastquest-cli --help
```

## Where your files are

| What | Where |
|---|---|
| Accounts, options and settings | `~/.local/share/BeastQuest/Settings` |
| The game's own saved data | `~/.local/share/BeastQuest/SharedObjects` |
| Cache, safe to delete | `~/.cache/BeastQuest` |
| Logs | `~/.local/state/BeastQuest/Logs` |
| AI Control's socket | `BeastQuest-control` in `$XDG_RUNTIME_DIR`, or `/tmp/beastquest-<your user number>` without one |

If you set `XDG_DATA_HOME`, `XDG_CACHE_HOME` or `XDG_STATE_HOME`, BeastQuest follows it. Only your own user can read these files. The same goes for anything you export, so change a file's permissions before you share it with another user on the same computer.

## What is different from the Mac

- **C# scripts need the .NET 10 runtime and a supported kernel.** Both packages include the helper. BeastQuest looks for `dotnet` on your path. The safety box needs x86-64 Linux, Landlock ABI 3 or newer (introduced in Linux 6.2) and seccomp filters. A kernel version alone does not guarantee these are enabled. If a check fails, the script stays off and the Scripts window explains why. Other bots and scripts still work. See [the Linux safety box](SECURITY.md#linux-c-scripts).
- **Discord alerts need the keyring.** The address is stored there and nowhere else. With no keyring, or a locked one, BeastQuest tells you it can't save the address. Unlock or install a keyring and save it again.
- **Starting BeastQuest twice** asks the first window to come forward. On Wayland the desktop decides whether that is allowed; some only mark the window as wanting attention.
- **H.264 video** isn't set up. The game itself doesn't need it.

## Build it yourself

On Ubuntu 22.04 or newer:

```bash
sudo apt install build-essential clang lld cmake pkg-config git curl unzip openjdk-17-jdk-headless \
  libasound2-dev libudev-dev libfontconfig-dev libfreetype6-dev libssl-dev libdbus-1-dev \
  libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev libxi-dev libxrandr-dev \
  libxcb1-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libgtk-3-dev \
  binutils squashfs-tools desktop-file-utils rpm cpio
```

Building the helper requires the .NET 10 SDK. You also need Rust 1.99.1 through [rustup](https://rustup.rs) (`rust-toolchain.toml` picks the version) and [bun](https://bun.sh). Then, from the source folder:

```bash
./scripts/build-linux.sh --release
```

The AppImage, the `.deb`, the `.rpm` and their checksums land in `target/release/linux/`. The build downloads one small file, the starter at the front of every AppImage, from the AppImage project, and stops if it isn't the exact file expected. It ends by checking all three packages, and gives them their names only if they pass. You can run that check again:

```bash
bun scripts/audit-release.ts target/release/linux/*.AppImage target/release/linux/*.deb target/release/linux/*.rpm
```

`--debug` builds faster, without the check. `--no-build` packages what is already compiled. A package built on a newer Ubuntu may not start on an older one, so use 22.04 for a copy you want to share. The check refuses a package that needs anything newer.

The check also compares every packaged file with the reviewed list in `scripts/release-manifest.txt`. If you changed a packaged file on purpose, run `scripts/build-linux.sh --release --write-manifest` and read the difference before you commit it.

### Check the C# helper

Run `scripts/linux-box-test.sh` from a normal Linux terminal with the build tools above. It creates temporary files and a local control connection, checks the file policy, compiles a sample, runs it with and without a cache, and sends Stop. It needs no game account. An enclosing sandbox can affect the results.

### Compare your build with a copy you were given

Build the same version on Ubuntu 22.04 with Rust 1.99.1. Then compare what is inside, leaving out dates:

```bash
dpkg-deb -x beastquest_given_amd64.deb given
dpkg-deb -x target/release/linux/beastquest_*_amd64.deb mine
diff -r given mine
```

The licences, icons and menu entry should be the same. The two programs can differ if your compiler or its libraries are a different version.

## Run the tests

```bash
cargo test -p grimlite_bot -p grimlite_egui -p beastquest -p beastquest-cli \
  --no-default-features --features beastquest/software_video,beastquest/external_video,beastquest/lzma,beastquest/jpegxr,beastquest/fontconfig-dlopen
bun test scripts
```

The keyring test is skipped, because it needs a keyring of its own. It has three cases. Each runs in a separate session, so your own keyring isn't touched:

```bash
TEST="cargo test -p grimlite_bot --lib alerts::vault::keyring::tests::the_real_keyring -- --exact --ignored"

# No keyring at all
env -u DBUS_SESSION_BUS_ADDRESS -u XDG_RUNTIME_DIR BQ_KEYRING_CASE=missing $TEST

# An open keyring
HOME_FOR_TEST="$(mktemp -d)"
XDG_DATA_HOME="$HOME_FOR_TEST" BQ_KEYRING_CASE=open dbus-run-session -- sh -c \
  "printf test | gnome-keyring-daemon --unlock --components=secrets >/dev/null; $TEST"

# A locked keyring
XDG_DATA_HOME="$HOME_FOR_TEST" BQ_KEYRING_CASE=locked dbus-run-session -- sh -c \
  "printf test | gnome-keyring-daemon --unlock --components=secrets >/dev/null; secret-tool lock --collection=login; $TEST"
```

These need `dbus`, `gnome-keyring` and `libsecret-tools`.
