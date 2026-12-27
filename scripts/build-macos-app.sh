#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"
APP_NAME="BeastQuest"
BIN_NAME="beastquest"
# The command line and MCP front end for Options > AI Control, shipped next to the app.
CLI_NAME="beastquest-cli"
# The app's cargo features; the licence file is generated for exactly this set.
APP_FEATURES="software_video,external_video,lzma,jpegxr,fontconfig-dlopen"

PROFILE="release"
DO_BUILD=1
DO_RUN=0

for arg in "$@"; do
    case "$arg" in
        --release) PROFILE="release" ;;
        --debug) PROFILE="debug" ;;
        --no-build) DO_BUILD=0 ;;
        --run) DO_RUN=1 ;;
        *)
            echo "Usage: $0 [--debug|--release] [--no-build] [--run]" >&2
            exit 1
            ;;
    esac
done

# The bundle and
# its staged binaries always stay in this checkout's own target folder.
STAGE_DIR="$ROOT_DIR/target/$PROFILE/bundle-stage"
BUNDLE_DIR="$ROOT_DIR/target/$PROFILE/bundle/${APP_NAME}.app"
CONTENTS_DIR="$BUNDLE_DIR/Contents"
MACOS_DIR="$CONTENTS_DIR/MacOS"
RESOURCES_DIR="$CONTENTS_DIR/Resources"

if [[ "$DO_BUILD" -eq 1 && "$PROFILE" == "release" ]]; then
    # A release build is handed to other people, so it must not carry the build machine's
    # paths (they hold the builder's account name). Rust paths (panic locations, file!())
    # and C paths (__FILE__ in bundled C libraries) are rewritten at compile time. For
    # rustc the last matching rule wins, so the most specific prefixes come last.
    BQ_CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
    BQ_RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
    REMAP_RUST=(
        "--remap-path-prefix=$HOME=~"
        "--remap-path-prefix=$BQ_RUSTUP_HOME=/rustup"
        "--remap-path-prefix=$BQ_CARGO_HOME=/cargo"
        "--remap-path-prefix=$ROOT_DIR=/beastquest"
    )
    if [[ -n "${CARGO_TARGET_DIR:-}" ]]; then
        REMAP_RUST+=("--remap-path-prefix=$CARGO_TARGET_DIR=/target")
    fi
    REMAP_C=(
        "-ffile-prefix-map=$HOME=~"
        "-ffile-prefix-map=$BQ_RUSTUP_HOME=/rustup"
        "-ffile-prefix-map=$BQ_CARGO_HOME=/cargo"
        "-ffile-prefix-map=$ROOT_DIR=/beastquest"
    )
    if [[ -n "${CARGO_TARGET_DIR:-}" ]]; then
        REMAP_C+=("-ffile-prefix-map=$CARGO_TARGET_DIR=/target")
    fi
    # RUSTFLAGS and CFLAGS are split on whitespace, so a path with a space cannot be
    # remapped this way. Refuse rather than ship a binary that names the build machine.
    for remap_dir in "$HOME" "$BQ_RUSTUP_HOME" "$BQ_CARGO_HOME" "$ROOT_DIR" "${CARGO_TARGET_DIR:-}"; do
        if [[ "$remap_dir" =~ [[:space:]] ]]; then
            echo "Error: release builds need paths without spaces; found: '$remap_dir'" >&2
            echo "Move the checkout (or CARGO_HOME / RUSTUP_HOME) to a path without spaces." >&2
            exit 1
        fi
    done
    export RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }${REMAP_RUST[*]}"
    export CFLAGS="${CFLAGS:+$CFLAGS }${REMAP_C[*]}"
    export CXXFLAGS="${CXXFLAGS:+$CXXFLAGS }${REMAP_C[*]}"
fi

# BQ_CARGO replaces the cargo command, split on spaces (for example a wrapper that keeps
# checkouts apart in a shared build folder: BQ_CARGO="bun /path/to/bqcargo.ts").
read -r -a CARGO_CMD <<< "${BQ_CARGO:-cargo}"
# Ask cargo where it writes: a wrapper may choose the folder itself, and guessing wrong
# packages an older binary without any error.
CARGO_OUT_DIR="$("${CARGO_CMD[@]}" metadata --format-version 1 --no-deps --manifest-path "$ROOT_DIR/Cargo.toml" | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')"
[[ -n "$CARGO_OUT_DIR" ]] || { echo "Error: cargo did not report its output folder" >&2; exit 1; }

if [[ "$DO_BUILD" -eq 1 ]]; then
    echo "==> Building $BIN_NAME ($PROFILE)..."
    CARGO_ARGS=(
        build -p "$BIN_NAME"
        --manifest-path "$ROOT_DIR/Cargo.toml"
        --no-default-features
        --features "$APP_FEATURES"
    )
    if [[ "$PROFILE" == "release" ]]; then
        CARGO_ARGS+=(--release)
    fi
    # Each binary is copied out the moment its build ends: in a shared target folder another
    # checkout's build may replace it afterwards.
    mkdir -p "$STAGE_DIR"
    "${CARGO_CMD[@]}" "${CARGO_ARGS[@]}"
    cp "$CARGO_OUT_DIR/$PROFILE/$BIN_NAME" "$STAGE_DIR/$BIN_NAME"
    echo "==> Building $CLI_NAME ($PROFILE)..."
    CLI_ARGS=(build -p "$CLI_NAME" --manifest-path "$ROOT_DIR/Cargo.toml")
    if [[ "$PROFILE" == "release" ]]; then
        CLI_ARGS+=(--release)
    fi
    "${CARGO_CMD[@]}" "${CLI_ARGS[@]}"
    cp "$CARGO_OUT_DIR/$PROFILE/$CLI_NAME" "$STAGE_DIR/$CLI_NAME"
else
    # --no-build: package what the last cargo build left in the output folder.
    mkdir -p "$STAGE_DIR"
    for staged in "$BIN_NAME" "$CLI_NAME"; do
        if [[ -f "$CARGO_OUT_DIR/$PROFILE/$staged" ]]; then
            cp "$CARGO_OUT_DIR/$PROFILE/$staged" "$STAGE_DIR/$staged"
        fi
    done
fi

BIN_PATH="$STAGE_DIR/$BIN_NAME"
if [[ ! -f "$BIN_PATH" ]]; then
    echo "Error: Binary not found at $BIN_PATH" >&2
    exit 1
fi
CLI_PATH="$STAGE_DIR/$CLI_NAME"
if [[ ! -f "$CLI_PATH" ]]; then
    echo "Error: Binary not found at $CLI_PATH" >&2
    exit 1
fi

echo "==> Assembling ${APP_NAME}.app ($PROFILE)..."
mkdir -p "$MACOS_DIR" "$RESOURCES_DIR"

# Copy then rename: a new file replaces the old one, so a copy of BeastQuest still running
# from this bundle keeps its own (unchanged) executable instead of having it overwritten.
cp "$BIN_PATH" "$MACOS_DIR/$BIN_NAME.new"
chmod +x "$MACOS_DIR/$BIN_NAME.new"
mv -f "$MACOS_DIR/$BIN_NAME.new" "$MACOS_DIR/$BIN_NAME"
cp "$CLI_PATH" "$MACOS_DIR/$CLI_NAME.new"
chmod +x "$MACOS_DIR/$CLI_NAME.new"
mv -f "$MACOS_DIR/$CLI_NAME.new" "$MACOS_DIR/$CLI_NAME"
cp "$ROOT_DIR/app/packages/macOS/Contents/Info.plist" "$CONTENTS_DIR/Info.plist"
# Finder, the zip and the dmg name the version in Info.plist, the app itself the one in Cargo.toml.
CARGO_VERSION="$(sed -n 's/^version = "\(.*\)"$/\1/p' "$ROOT_DIR/Cargo.toml" | head -1)"
for key in CFBundleShortVersionString CFBundleVersion; do
    if [[ "$(/usr/libexec/PlistBuddy -c "Print :$key" "$CONTENTS_DIR/Info.plist")" != "$CARGO_VERSION" ]]; then
        echo "Error: $key in app/packages/macOS/Contents/Info.plist is not $CARGO_VERSION, the version in Cargo.toml" >&2
        exit 1
    fi
done
printf 'APPL????' > "$CONTENTS_DIR/PkgInfo"

# Copy pre-generated .icns icon (fast, no regeneration needed on every debug build)
ICNS_SRC="$ROOT_DIR/app/assets/BeastQuest.icns"
if [[ -f "$ICNS_SRC" ]]; then
    cp "$ICNS_SRC" "$RESOURCES_DIR/BeastQuest.icns"
fi

# BeastQuest ships no bot files (owner, 20261222): they are downloaded from their own
# repositories inside the app. This clears the copy an earlier build left in the bundle.
rm -rf "$RESOURCES_DIR/bots"

# The C# helper (release builds): skua-runner published self-contained for arm64, so it carries
# its own .NET runtime and people given the app need no .NET install. scripts/runner-bundle.ts
# makes the folder need nothing but itself and the system. Everything in it may be passed on:
# BeastQuest's own helper and script library, the .NET runtime and MIT packages. Debug bundles use the project's own build.
RUNNER_DIR="$RESOURCES_DIR/skua-runner"
RUNNER_CARRIED="$ROOT_DIR/target/$PROFILE/skua-runner-carried.json"
rm -rf "$RUNNER_DIR"
if [[ "$PROFILE" == "release" ]]; then
    if ! command -v dotnet >/dev/null 2>&1; then
        echo "Error: a release build bundles the C# helper and needs the .NET SDK (brew install dotnet)" >&2
        exit 1
    fi
    echo "==> Publishing the C# helper (self-contained, arm64)..."
    RUNNER_PUBLISH="$ROOT_DIR/target/$PROFILE/skua-runner-publish"
    RUNNER_LOG="$ROOT_DIR/target/$PROFILE/skua-runner-publish.log"
    rm -rf "$RUNNER_PUBLISH"
    # No debug symbols and source paths mapped (ContinuousIntegrationBuild), so nothing names
    # this machine; build files go under target/ (--artifacts-path), never into skua-runner/src.
    DOTNET_ARGS=(
        publish "$ROOT_DIR/skua-runner/src/SkuaRunner/SkuaRunner.csproj"
        -c Release -r osx-arm64 --self-contained true
        -p:UseAppHost=true -p:DebugType=none -p:DebugSymbols=false -p:ContinuousIntegrationBuild=true
        --artifacts-path "$ROOT_DIR/target/$PROFILE/skua-runner-build"
        -o "$RUNNER_PUBLISH"
    )
    # BQ_NUGET_SOURCE replaces NuGet's sources (a local folder keeps the build offline).
    if [[ -n "${BQ_NUGET_SOURCE:-}" ]]; then
        DOTNET_ARGS+=(--source "$BQ_NUGET_SOURCE")
    fi
    if ! DOTNET_CLI_TELEMETRY_OPTOUT=1 DOTNET_NOLOGO=1 DOTNET_SKIP_FIRST_TIME_EXPERIENCE=1 \
        dotnet "${DOTNET_ARGS[@]}" > "$RUNNER_LOG" 2>&1; then
        tail -20 "$RUNNER_LOG" >&2
        echo "Error: publishing the C# helper failed (full log: $RUNNER_LOG)" >&2
        exit 1
    fi
    bun "$ROOT_DIR/scripts/runner-bundle.ts" "$RUNNER_PUBLISH" --carried-out "$RUNNER_CARRIED"
    cp -R "$RUNNER_PUBLISH" "$RUNNER_DIR"
    # Data files read only; the helper program the only executable.
    chmod 755 "$RUNNER_DIR"
    find "$RUNNER_DIR" -type f -exec chmod 644 {} +
    chmod 755 "$RUNNER_DIR/skua-runner"
fi

# Bundle license & third-party notices inside Contents/Resources/licenses
mkdir -p "$RESOURCES_DIR/licenses"
cp "$ROOT_DIR/LICENSE" "$RESOURCES_DIR/licenses/LICENSE"
cp "$ROOT_DIR/THIRD-PARTY-NOTICES.md" "$RESOURCES_DIR/licenses/THIRD-PARTY-NOTICES.md"
if [[ -f "$ROOT_DIR/ruffle/LICENSE.md" ]]; then
    cp "$ROOT_DIR/ruffle/LICENSE.md" "$RESOURCES_DIR/licenses/RUFFLE-LICENSE.md"
fi
if [[ -f "$ROOT_DIR/app/assets/OpenH264-license.txt" ]]; then
    cp "$ROOT_DIR/app/assets/OpenH264-license.txt" "$RESOURCES_DIR/licenses/OpenH264-license.txt"
fi
cp "$ROOT_DIR/app/assets/SOURCE.txt" "$RESOURCES_DIR/licenses/SOURCE.txt"
# Every package compiled into the two binaries, with its licence texts (generated from
# Cargo.lock; --check fails the build on a package with no usable licence).
if ! command -v bun >/dev/null 2>&1; then
    echo "Error: bun is required to write the licence file (scripts/third-party-licenses.ts)" >&2
    exit 1
fi
LICENSE_ARGS=(--check --features "$APP_FEATURES" --out "$RESOURCES_DIR/licenses/THIRD-PARTY-LICENSES.txt")
if [[ -d "$RUNNER_DIR" ]]; then
    LICENSE_ARGS+=(--runner "$RUNNER_DIR" --runner-carried "$RUNNER_CARRIED")
fi
bun "$ROOT_DIR/scripts/third-party-licenses.ts" "${LICENSE_ARGS[@]}"

# Signing. BeastQuest is never signed with a developer identity and never notarized: both
# binaries get an ad hoc signature (no certificate, no account), which is what macOS needs
# to run code at all. People who are given the app approve it once per Mac
# (docs/FIRST-OPEN.md). Nested code is signed before the bundle that holds it; no --deep.
# Every program and library runs under the hardened runtime (--options runtime): macOS then
# ignores DYLD_* variables, so no library can be injected at launch. The app and the CLI load
# only libraries signed by the same signer or by Apple; their entitlements file is empty and
# stays empty. The C# helper alone holds the two entitlements .NET needs under ad hoc signing
# (app/assets/skua-runner.entitlements.plist says why each is needed and what replaces library
# validation). The audit fails a build without the runtime flag, with any other entitlement,
# or with either of the helper's anywhere else.
ENTITLEMENTS="$ROOT_DIR/app/assets/macOSEntitlements.plist"
RUNNER_ENTITLEMENTS="$ROOT_DIR/app/assets/skua-runner.entitlements.plist"
if command -v codesign >/dev/null 2>&1; then
    SIGN_IDENTITY="${SIGN_IDENTITY:--}"
    SIGN_ARGS=(--force --sign "$SIGN_IDENTITY" --options runtime)
    if [[ "$SIGN_IDENTITY" == "-" ]]; then
        echo "==> Signing ad hoc, hardened runtime"
    else
        SIGN_ARGS+=(--timestamp)
    fi
    if [[ -d "$RUNNER_DIR" ]]; then
        for runner_lib in "$RUNNER_DIR"/*.dylib; do
            codesign "${SIGN_ARGS[@]}" "$runner_lib"
        done
        codesign "${SIGN_ARGS[@]}" --entitlements "$RUNNER_ENTITLEMENTS" "$RUNNER_DIR/skua-runner"
    fi
    codesign "${SIGN_ARGS[@]}" "$MACOS_DIR/$CLI_NAME"
    # An ad-hoc signature is otherwise known to macOS only by the hash of this exact build, so
    # every rebuild asks again for the Documents folder. Naming the app by its bundle id keeps
    # the owner's answer from one build to the next. A real SIGN_IDENTITY needs none of this.
    APP_SIGN_ARGS=("${SIGN_ARGS[@]}")
    if [[ "$SIGN_IDENTITY" == "-" ]]; then
        APP_SIGN_ARGS+=(-r='designated => identifier "app.beastquest.mac"')
    fi
    codesign "${APP_SIGN_ARGS[@]}" --entitlements "$ENTITLEMENTS" "$BUNDLE_DIR"
    codesign --verify --strict "$BUNDLE_DIR"
fi

# Touch bundle root so macOS Finder/Dock refreshes the icon cache
touch "$BUNDLE_DIR"

# A release build must pass the distribution audit (scripts/audit-release.ts): no input
# monitoring or screen capture APIs, nothing that identifies the builder, no unlisted files,
# programs, hosts, Info.plist keys or entitlements. A failing audit fails the build. Then
# these are written next to the app:
#   BeastQuest.app.sha256               sha256 of every file in the app, checked from this
#                                       folder with `shasum -a 256 -c BeastQuest.app.sha256`
#   BeastQuest.app.audit.txt            the audit report for this exact build
#   BeastQuest-<version>-mac.zip        the app and the two files above (no extended
#                                       attributes, no owner names)
#   BeastQuest-<version>-mac.zip.sha256 the zip's checksum, to send by another channel
if [[ "$PROFILE" == "release" ]]; then
    # One plain line while the owner's personal-details list (scripts/personal-details.ts)
    # still lacks an expected entry; it never fails the build.
    bun "$ROOT_DIR/scripts/personal-details.ts" reminders || true
    echo "==> Auditing ${APP_NAME}.app..."
    VERSION="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$CONTENTS_DIR/Info.plist")"
    DIST_DIR="$(dirname "$BUNDLE_DIR")"
    APP_DIR_NAME="$(basename "$BUNDLE_DIR")"
    SUMS_NAME="${APP_DIR_NAME}.sha256"
    AUDIT_NAME="${APP_DIR_NAME}.audit.txt"
    ZIP_NAME="${APP_NAME}-${VERSION}-mac.zip"
    # What an earlier build left beside the app must not outlive a failed one.
    ZIP_PARTIAL="$ZIP_NAME.partial"
    rm -f "$DIST_DIR/$ZIP_NAME" "$DIST_DIR/$ZIP_NAME.sha256" "$DIST_DIR/$ZIP_PARTIAL" "$DIST_DIR/$AUDIT_NAME" "$DIST_DIR/$SUMS_NAME"
    AUDIT_TMP="$(mktemp)"
    if ! bun "$ROOT_DIR/scripts/audit-release.ts" "$BUNDLE_DIR" > "$AUDIT_TMP"; then
        cat "$AUDIT_TMP"
        rm -f "$AUDIT_TMP"
        echo "Error: the release audit failed; nothing was packaged" >&2
        exit 1
    fi
    cat "$AUDIT_TMP"
    mv "$AUDIT_TMP" "$DIST_DIR/$AUDIT_NAME"
    chmod 644 "$DIST_DIR/$AUDIT_NAME"
    # Every file, sorted, with paths that start at the app's folder name.
    (cd "$DIST_DIR" && find "$APP_DIR_NAME" -type f -print0 | LC_ALL=C sort -z \
        | xargs -0 shasum -a 256 > "$SUMS_NAME")
    (cd "$DIST_DIR" && shasum -a 256 -c --quiet "$SUMS_NAME")
    echo "==> Packaging $ZIP_NAME..."
    # The zip is written under a .partial name and gets its real name and its checksum only
    # after the identity scan passes (a zip is scanned by what it holds, never by its
    # compressed bytes), so a failed build never leaves a zip or checksum that looks finished.
    # -X leaves out owner ids and extended attributes; -y keeps symlinks as links.
    if ! (cd "$DIST_DIR" && zip -q -r -X -y "$ZIP_PARTIAL" "$APP_DIR_NAME" "$SUMS_NAME" "$AUDIT_NAME") \
        || ! bun "$ROOT_DIR/scripts/identity.ts" "$DIST_DIR/$ZIP_PARTIAL" "$DIST_DIR/$AUDIT_NAME" "$DIST_DIR/$SUMS_NAME"; then
        rm -f "$DIST_DIR/$ZIP_PARTIAL"
        echo "Error: packaging or its identity scan failed; no zip or checksum was written" >&2
        exit 1
    fi
    mv "$DIST_DIR/$ZIP_PARTIAL" "$DIST_DIR/$ZIP_NAME"
    (cd "$DIST_DIR" && shasum -a 256 "$ZIP_NAME" > "$ZIP_NAME.sha256")
    if ! bun "$ROOT_DIR/scripts/identity.ts" "$DIST_DIR/$ZIP_NAME.sha256"; then
        rm -f "$DIST_DIR/$ZIP_NAME" "$DIST_DIR/$ZIP_NAME.sha256"
        echo "Error: the checksum file failed the identity scan; no zip or checksum was kept" >&2
        exit 1
    fi
    echo "==> Beside the app (in $DIST_DIR):"
    echo "    $SUMS_NAME ($(wc -l < "$DIST_DIR/$SUMS_NAME" | tr -d ' ') files)"
    echo "    $AUDIT_NAME"
    echo "    $ZIP_NAME"
    echo "    $ZIP_NAME.sha256: $(cut -d' ' -f1 "$DIST_DIR/$ZIP_NAME.sha256")"
fi

echo "==> Ready: $BUNDLE_DIR"

if [[ "$DO_RUN" -eq 1 ]]; then
    open "$BUNDLE_DIR"
fi
