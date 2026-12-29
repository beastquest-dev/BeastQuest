#!/usr/bin/env bash
# Builds BeastQuest for 64-bit Linux and packages it as an AppImage, a .deb, and an .rpm.
# docs/LINUX.md lists the packages this needs and says how to install the result.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

BIN_NAME="beastquest"
CLI_NAME="beastquest-cli"
APP_ID="io.github.beastquest_dev.BeastQuest"
# The Mac build's features, with fontconfig loaded when the program runs instead of linked.
APP_FEATURES="software_video,external_video,lzma,jpegxr,fontconfig-dlopen"
PACKAGING="$ROOT_DIR/app/packages/linux"

# The small program at the front of every AppImage: one fixed release, checked by its sha256.
RUNTIME_RELEASE="20251108"
RUNTIME_URL="https://github.com/AppImage/type2-runtime/releases/download/$RUNTIME_RELEASE"

PROFILE="release"
DO_BUILD=1
WRITE_MANIFEST=0

usage() {
    echo "Usage: $0 [--release|--debug] [--no-build] [--write-manifest]" >&2
    echo "  --release   the build people are given; it must pass the release audit (default)" >&2
    echo "  --debug     quicker to build, not audited, not for sharing" >&2
    echo "  --no-build  package what the last cargo build left" >&2
    echo "  --write-manifest  after a planned change to what the packages hold: write the new file" >&2
    echo "              list to scripts/release-manifest.txt, to be read and committed" >&2
}

die() {
    echo "Error: $*" >&2
    exit 1
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --release) PROFILE="release" ;;
        --debug) PROFILE="debug" ;;
        --no-build) DO_BUILD=0 ;;
        --write-manifest) WRITE_MANIFEST=1 ;;
        -h|--help) usage; exit 0 ;;
        *) usage; exit 2 ;;
    esac
    shift
done
[[ "$WRITE_MANIFEST" -eq 0 || "$PROFILE" == "release" ]] || die "--write-manifest is for release builds"

[[ "$(uname -s)" == "Linux" ]] || die "this script runs on Linux; on a Mac use scripts/build-macos-app.sh"
ARCH="$(uname -m)"
case "$ARCH" in
    x86_64)
        DEB_ARCH="amd64"
        RUNTIME_SHA256="2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d"
        ;;
    aarch64)
        DEB_ARCH="arm64"
        RUNTIME_SHA256="00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444"
        ;;
    *) die "BeastQuest is built for 64-bit Linux only (this is $ARCH)" ;;
esac
for tool in bun readelf strip mksquashfs unsquashfs dpkg-deb rpmbuild rpm2cpio cpio sha256sum; do
    command -v "$tool" >/dev/null 2>&1 || die "$tool is needed (docs/LINUX.md lists the packages)"
done
[[ -f "$ROOT_DIR/ruffle/LICENSE.md" ]] || die "the ruffle folder is empty; run: git submodule update --init"

VERSION="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)"
[[ -n "$VERSION" ]] || die "no version in Cargo.toml"
# One date for every packaged file, so two builds of the same code match.
SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct 2>/dev/null || date +%s)}"
export SOURCE_DATE_EPOCH

if [[ "$PROFILE" == "release" ]]; then
    # Source paths end up inside a program. Give them neutral names, so nothing in it names
    # the machine or the person that built it. The last matching name wins, so the home folder
    # comes first.
    remap() {
        local from="$1" to="$2"
        [[ -n "$from" ]] || return 0
        if [[ "$from" =~ [[:space:]] ]]; then
            die "release builds need paths without spaces; found: '$from'"
        fi
        RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }--remap-path-prefix=$from=$to"
        CFLAGS="${CFLAGS:+$CFLAGS }-ffile-prefix-map=$from=$to"
        CXXFLAGS="${CXXFLAGS:+$CXXFLAGS }-ffile-prefix-map=$from=$to"
    }
    remap "$HOME" "~"
    remap "${RUSTUP_HOME:-$HOME/.rustup}" /rustup
    remap "${CARGO_HOME:-$HOME/.cargo}" /cargo
    remap "$ROOT_DIR" /beastquest
    remap "${CARGO_TARGET_DIR:-}" /target
    export RUSTFLAGS CFLAGS CXXFLAGS
fi

TARGET_DIR="$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')"
[[ -n "$TARGET_DIR" ]] || die "cargo did not report its output folder"
OUT_DIR="$TARGET_DIR/$PROFILE/linux"
STAGE_DIR="$OUT_DIR/stage"
APPDIR="$OUT_DIR/BeastQuest.AppDir"
DEB_DIR="$OUT_DIR/deb"
RPM_DIR="$OUT_DIR/rpmbuild"
RPM_ARCH="$ARCH"
APPIMAGE="$OUT_DIR/BeastQuest-$VERSION-$ARCH.AppImage"
DEB="$OUT_DIR/beastquest_${VERSION}_$DEB_ARCH.deb"
RPM="$OUT_DIR/beastquest-$VERSION-1.$RPM_ARCH.rpm"
AUDIT="$OUT_DIR/BeastQuest-$VERSION-linux.audit.txt"

# What an earlier build left must not outlive a failed one.
mkdir -p "$OUT_DIR"
rm -rf "${STAGE_DIR:?}" "${APPDIR:?}" "${DEB_DIR:?}" "${RPM_DIR:?}"
rm -f "${OUT_DIR:?}"/*.partial "${OUT_DIR:?}"/*.AppImage "${OUT_DIR:?}"/*.deb \
    "${OUT_DIR:?}"/*.rpm "${OUT_DIR:?}"/*.sha256 "${OUT_DIR:?}"/*.audit.txt
mkdir -p "$STAGE_DIR"

if [[ "$DO_BUILD" -eq 1 ]]; then
    PROFILE_ARGS=()
    [[ "$PROFILE" == "debug" ]] || PROFILE_ARGS=(--release)
    # Roslyn hashes generated source paths into file-local type names. Remap
    # both roots so the audited assemblies are identical across checkouts.
    DOTNET_CLI_TELEMETRY_OPTOUT=1 DOTNET_PROCESSOR_COUNT=3 nice -n 15 dotnet publish \
        skua-runner/src/SkuaRunner -c Release --artifacts-path "$TARGET_DIR/linux-managed" \
        "-p:PathMap=$TARGET_DIR/linux-managed=/bqbuild%2C$ROOT_DIR=/beastquest" -p:UseAppHost=false -p:DebugType=None \
        -p:DebugSymbols=false -p:ContinuousIntegrationBuild=true -o "$TARGET_DIR/$PROFILE/linux-helper"
    echo "==> Building $BIN_NAME ($PROFILE)..."
    cargo build --locked ${PROFILE_ARGS[@]+"${PROFILE_ARGS[@]}"} -p "$BIN_NAME" --no-default-features --features "$APP_FEATURES"
    echo "==> Building $CLI_NAME ($PROFILE)..."
    cargo build --locked ${PROFILE_ARGS[@]+"${PROFILE_ARGS[@]}"} -p "$CLI_NAME"
fi
for program in "$BIN_NAME" "$CLI_NAME"; do
    built="$TARGET_DIR/$PROFILE/$program"
    [[ -f "$built" ]] || die "no program at $built"
    strip --strip-debug -o "$STAGE_DIR/$program" "$built"
done

# The Debian package that carries each library a program is linked to. A library nobody listed
# stops the build: it would be missing on somebody else's computer. The newer name goes first:
# from Ubuntu 24.04 the old name libasound2 is also answered by an OSS stand-in (liboss4-salsa)
# without the functions the app calls, and apt picks it.
deb_package() {
    case "$1" in
        libc.so.6|libm.so.6|libdl.so.2|libpthread.so.0|librt.so.1|ld-linux-*) ;;
        libgcc_s.so.1) echo "libgcc-s1" ;;
        libstdc++.so.6) echo "libstdc++6" ;;
        libasound.so.2) echo "libasound2t64 | libasound2" ;;
        libudev.so.1) echo "libudev1" ;;
        libssl.so.3|libcrypto.so.3) echo "libssl3t64 | libssl3" ;;
        libfontconfig.so.1) echo "libfontconfig1" ;;
        libfreetype.so.6) echo "libfreetype6" ;;
        *) die "a program is linked to $1, which no package is listed for" ;;
    esac
}

# The RPM capability name for each linked library soname (works on Fedora, RHEL, openSUSE).
rpm_dep() {
    case "$1" in
        libc.so.6|libm.so.6|libdl.so.2|libpthread.so.0|librt.so.1|ld-linux-*) ;;
        libgcc_s.so.1|libstdc++.so.6|libasound.so.2|libudev.so.1|libssl.so.3|libcrypto.so.3|libfontconfig.so.1|libfreetype.so.6)
            echo "$1()(64bit)"
            ;;
        *) die "a program is linked to $1, which no RPM capability is listed for" ;;
    esac
}

LINKED="$(LC_ALL=C readelf -dW "$STAGE_DIR/$BIN_NAME" "$STAGE_DIR/$CLI_NAME" \
    | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p' | sort -u)"
[[ -n "$LINKED" ]] || die "could not read which libraries the programs are linked to"
GLIBC="$(LC_ALL=C readelf -VW "$STAGE_DIR/$BIN_NAME" "$STAGE_DIR/$CLI_NAME" \
    | grep -o 'GLIBC_[0-9][0-9.]*' | sed 's/GLIBC_//' | sort -uV | tail -1)"
[[ -n "$GLIBC" ]] || die "could not read which C library the programs need"
# Loaded when the window opens rather than linked.
PACKAGES=(libfontconfig1 libx11-6 libx11-xcb1 libxcursor1 libxi6 libxkbcommon0 libxkbcommon-x11-0
    libwayland-client0 libvulkan1)
RPM_REQUIRES=("libc.so.6(GLIBC_$GLIBC)(64bit)" "libfontconfig.so.1()(64bit)" "libX11.so.6()(64bit)"
    "libX11-xcb.so.1()(64bit)" "libXcursor.so.1()(64bit)" "libXi.so.6()(64bit)"
    "libxkbcommon.so.0()(64bit)" "libxkbcommon-x11.so.0()(64bit)"
    "libwayland-client.so.0()(64bit)" "libvulkan.so.1()(64bit)")
while IFS= read -r library; do
    package="$(deb_package "$library")"
    [[ -z "$package" ]] || PACKAGES+=("$package")
    cap="$(rpm_dep "$library")"
    [[ -z "$cap" ]] || RPM_REQUIRES+=("$cap")
done <<< "$LINKED"
DEPENDS="libc6 (>= $GLIBC)"
while IFS= read -r package; do
    DEPENDS+=", $package"
done < <(printf '%s\n' "${PACKAGES[@]}" | LC_ALL=C sort -u)
RPM_REQ_LIST="$(printf '%s\n' "${RPM_REQUIRES[@]}" | LC_ALL=C sort -u | paste -sd ', ' - | sed 's/,/, /g')"

echo "==> Assembling BeastQuest $VERSION..."
SHARE="$APPDIR/usr/share"
DOC="$SHARE/doc/beastquest"
install -Dm755 "$STAGE_DIR/$BIN_NAME" "$APPDIR/usr/bin/$BIN_NAME"
install -Dm755 "$STAGE_DIR/$CLI_NAME" "$APPDIR/usr/bin/$CLI_NAME"
# The shared helper probe looks beside bin, under Resources/skua-runner.
HELPER="$APPDIR/usr/Resources/skua-runner"
mkdir -p "$HELPER"
for file in BeastQuest.ScriptApi.dll CommunityToolkit.Mvvm.dll Microsoft.CodeAnalysis.CSharp.dll \
    Microsoft.CodeAnalysis.dll Newtonsoft.Json.dll skua-runner.dll skua-runner.{deps,runtimeconfig}.json; do
    install -m644 "$TARGET_DIR/$PROFILE/linux-helper/$file" "$HELPER/$file"
done
echo "==> C# helper size in bytes: $(du -sb "$HELPER" | cut -f1)"
install -Dm644 "$PACKAGING/beastquest.desktop" "$SHARE/applications/beastquest.desktop"
for size in 16 32 64 128 256 512; do
    install -Dm644 "$PACKAGING/icons/$size.png" "$SHARE/icons/hicolor/${size}x$size/apps/beastquest.png"
done
mkdir -p "$SHARE/metainfo" "$DOC/licenses"
sed -e "s/@VERSION@/$VERSION/" -e "s/@DATE@/$(date -u -d "@$SOURCE_DATE_EPOCH" +%Y-%m-%d)/" \
    "$PACKAGING/$APP_ID.metainfo.xml" > "$SHARE/metainfo/$APP_ID.metainfo.xml"
cp "$PACKAGING/copyright" "$DOC/copyright"
cp LICENSE THIRD-PARTY-NOTICES.md app/assets/OpenH264-license.txt "$DOC/licenses/"
cp ruffle/LICENSE.md "$DOC/licenses/RUFFLE-LICENSE.md"
# The Mac app's text, pointed at the Linux download and its guide.
sed -e 's/beside the DMG/beside the download/' -e 's/as your DMG/as your download/' \
    -e 's|docs/SECURITY.md in|docs/LINUX.md in|' app/assets/SOURCE.txt > "$DOC/licenses/SOURCE.txt"
if grep -qE 'DMG|SECURITY\.md' "$DOC/licenses/SOURCE.txt" \
    || ! grep -q 'docs/LINUX.md' "$DOC/licenses/SOURCE.txt"; then
    die "app/assets/SOURCE.txt changed; update the lines this script rewrites for Linux"
fi
# Every package compiled into the two programs, with its licence texts.
bun scripts/third-party-licenses.ts --check --features "$APP_FEATURES" --out "$DOC/licenses/THIRD-PARTY-LICENSES.txt"
chmod -R u=rwX,go=rX "$APPDIR"

echo "==> Packaging $(basename "$DEB")..."
mkdir -p "$DEB_DIR/DEBIAN"
cp -a "$APPDIR/usr" "$DEB_DIR/usr"
cat > "$DEB_DIR/DEBIAN/control" <<CONTROL
Package: beastquest
Version: $VERSION
Architecture: $DEB_ARCH
Maintainer: BeastQuest contributors <beastquest-dev@users.noreply.github.com>
Installed-Size: $(du -k --apparent-size -s "$DEB_DIR/usr" | cut -f1)
Depends: $DEPENDS
Recommends: mesa-vulkan-drivers | vulkan-driver, xdg-utils, gnome-keyring | kwalletmanager
Section: games
Priority: optional
Homepage: https://github.com/beastquest-dev/BeastQuest
Description: AdventureQuest Worlds client with bots
 BeastQuest plays AdventureQuest Worlds in its own window, with no browser and
 no Flash Player. It opens several accounts in tabs, runs bots and scripts, and
 keeps saved accounts on this computer only.
CONTROL
(cd "$DEB_DIR" && find usr -type f -print0 | LC_ALL=C sort -z | xargs -0 md5sum > DEBIAN/md5sums)
chmod -R u=rwX,go=rX "$DEB_DIR"
find "$DEB_DIR" -exec touch -h -d "@$SOURCE_DATE_EPOCH" {} +
dpkg-deb --root-owner-group -Zxz --build "$DEB_DIR" "$DEB.partial" >/dev/null

echo "==> Packaging $(basename "$RPM")..."
mkdir -p "$RPM_DIR"/{BUILD,RPMS,SOURCES,SPECS,SRPMS,BUILDROOT}
RPM_FILES_LIST="$RPM_DIR/files.list"
(cd "$APPDIR" && find usr -mindepth 1 \( -type f -o -type l \) | LC_ALL=C sort | sed 's|^|/|') > "$RPM_FILES_LIST"
cat > "$RPM_DIR/SPECS/beastquest.spec" <<SPEC
%global debug_package %{nil}
%global _build_id_links none
%global __strip /bin/true
%global __os_install_post %{nil}
%global _binary_payload w2.xzdio
%global _source_payload w2.xzdio
%global _rpmfilename %%{ARCH}/%%{NAME}-%%{VERSION}-%%{RELEASE}.%%{ARCH}.rpm

Name: beastquest
Version: $VERSION
Release: 1
Summary: AdventureQuest Worlds client with bots
License: GPL-3.0-or-later
URL: https://github.com/beastquest-dev/BeastQuest
AutoReqProv: no
Requires: $RPM_REQ_LIST
Recommends: xdg-utils

%description
BeastQuest plays AdventureQuest Worlds in its own window, with no browser and
no Flash Player. It opens several accounts in tabs, runs bots and scripts, and
keeps saved accounts on this computer only.

%install
rm -rf %{buildroot}
mkdir -p %{buildroot}
cp -a "$APPDIR/usr" %{buildroot}/usr
find %{buildroot} -exec touch -h -d "@$SOURCE_DATE_EPOCH" {} +

%files -f $RPM_FILES_LIST
%defattr(-,root,root,-)
SPEC
rpmbuild -bb --nodeps --target "$RPM_ARCH-linux" \
    --define "_topdir $RPM_DIR" \
    --define "_buildhost beastquest" \
    --define "_clamp_mtime_to_source_date_epoch 1" \
    --define "use_source_date_epoch_as_buildtime 1" \
    "$RPM_DIR/SPECS/beastquest.spec" >/dev/null
BUILT_RPM="$RPM_DIR/RPMS/$RPM_ARCH/beastquest-$VERSION-1.$RPM_ARCH.rpm"
[[ -f "$BUILT_RPM" ]] || die "rpmbuild did not produce $BUILT_RPM"
cp "$BUILT_RPM" "$RPM.partial"

echo "==> Packaging $(basename "$APPIMAGE")..."
RUNTIME="${BQ_APPIMAGE_RUNTIME:-$TARGET_DIR/appimage-runtime-$RUNTIME_RELEASE-$ARCH}"
if [[ ! -f "$RUNTIME" ]]; then
    command -v curl >/dev/null 2>&1 || die "curl is needed to fetch the AppImage runtime"
    curl --proto '=https' --proto-redir '=https' -fsSL --retry 2 -o "$RUNTIME.partial" "$RUNTIME_URL/runtime-$ARCH"
    mv "$RUNTIME.partial" "$RUNTIME"
fi
echo "$RUNTIME_SHA256  $RUNTIME" | sha256sum -c --quiet - \
    || die "$RUNTIME is not the AppImage runtime this script expects; remove it and run again"
install -m755 "$PACKAGING/AppRun" "$APPDIR/AppRun"
install -m644 "$PACKAGING/AppImage-runtime-license.txt" "$DOC/licenses/AppImage-runtime-license.txt"
install -m644 "$PACKAGING/beastquest.desktop" "$APPDIR/beastquest.desktop"
install -m644 "$PACKAGING/icons/256.png" "$APPDIR/beastquest.png"
ln -s beastquest.png "$APPDIR/.DirIcon"
find "$APPDIR" -exec touch -h -d "@$SOURCE_DATE_EPOCH" {} +
# mksquashfs takes its dates from SOURCE_DATE_EPOCH.
mksquashfs "$APPDIR" "$OUT_DIR/squashfs.partial" -all-root -noappend -no-xattrs -comp zstd -quiet -no-progress
cat "$RUNTIME" "$OUT_DIR/squashfs.partial" > "$APPIMAGE.partial"
rm -f "$OUT_DIR/squashfs.partial"
chmod 755 "$APPIMAGE.partial"
chmod 644 "$DEB.partial" "$RPM.partial"

# A release build must pass the release audit before its packages get their real names.
if [[ "$PROFILE" == "release" ]]; then
    bun scripts/personal-details.ts reminders || true
    if [[ "$WRITE_MANIFEST" -eq 1 ]]; then
        bun scripts/audit-release.ts --write-manifest "$APPIMAGE.partial" "$DEB.partial" "$RPM.partial"
    fi
    echo "==> Auditing the packages..."
    if ! bun scripts/audit-release.ts "$APPIMAGE.partial" "$DEB.partial" "$RPM.partial" > "$AUDIT.partial"; then
        cat "$AUDIT.partial"
        rm -f "${OUT_DIR:?}"/*.partial
        die "the release audit failed; nothing was packaged"
    fi
    cat "$AUDIT.partial"
    if ! bun scripts/identity.ts "$AUDIT.partial"; then
        rm -f "${OUT_DIR:?}"/*.partial
        die "the audit report failed the identity scan; nothing was packaged"
    fi
    mv "$AUDIT.partial" "$AUDIT"
fi
echo "==> Ready in $OUT_DIR:"
for package in "$APPIMAGE" "$DEB" "$RPM"; do
    mv "$package.partial" "$package"
    name="$(basename "$package")"
    (cd "$OUT_DIR" && sha256sum "$name" > "$name.sha256")
    echo "    $name ($(du -h "$package" | cut -f1)), sha256 $(cut -d' ' -f1 "$package.sha256")"
done
