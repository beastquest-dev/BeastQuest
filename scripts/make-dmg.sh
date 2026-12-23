#!/usr/bin/env bash
# Makes BeastQuest-<version>-arm64.dmg (and its .sha256) from a release bundle, beside the
# bundle. The bundle must pass the release audit, and so must the copy inside the finished
# image; every file in the image, hidden ones included, is checked against the owner's
# personal-details list. Any failure leaves no image.
#
# Usage: scripts/make-dmg.sh [path/to/BeastQuest.app]
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP="${1:-$ROOT_DIR/target/release/bundle/BeastQuest.app}"
APP="${APP%/}"

die() { echo "Error: $*" >&2; exit 1; }

[[ $# -le 1 ]] || die "usage: $0 [path/to/BeastQuest.app]"
[[ -d "$APP" && ! -L "$APP" ]] || die "no app bundle at $APP (build one with scripts/build-macos-app.sh --release)"
[[ "$(basename "$APP")" == "BeastQuest.app" ]] || die "the bundle must be named BeastQuest.app"
VERSION="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$APP/Contents/Info.plist")"
[[ "$VERSION" =~ ^[0-9]+(\.[0-9]+)*$ ]] || die "unexpected version '$VERSION'"
OUT_DIR="$(cd "$(dirname "$APP")" && pwd)"
DMG_NAME="BeastQuest-${VERSION}-arm64.dmg"
# An older image of this version must not outlive a failed run.
for old in "${OUT_DIR:?}/${DMG_NAME:?}" "${OUT_DIR:?}/${DMG_NAME:?}.sha256"; do
    [[ ! -e "$old" ]] || unlink "$old"
done
bun "$ROOT_DIR/scripts/audit-release.ts" "$APP" || die "the bundle did not pass the release audit; no image was made"
[[ "$(lipo -archs "$APP/Contents/MacOS/beastquest")" == "arm64" ]] || die "the app is not an arm64 build"

WORK="$(mktemp -d)"
MOUNT="${WORK:?}/mount"
MOUNTED=0
cleanup() {
    if [[ "$MOUNTED" -eq 1 ]]; then
        hdiutil detach "$MOUNT" -quiet || hdiutil detach "$MOUNT" -force -quiet || {
            echo "Warning: could not eject $MOUNT; eject it by hand" >&2
            return
        }
    fi
    rm -rf "${WORK:?}"
}
trap cleanup EXIT

mkdir "$WORK/stage" "$MOUNT"
# No extended attributes: they can hold where a file came from.
ditto --norsrc --noextattr --noqtn "$APP" "$WORK/stage/BeastQuest.app"
ln -s /Applications "$WORK/stage/Applications"
hdiutil create -quiet -volname BeastQuest -srcfolder "$WORK/stage" -fs HFS+ -format UDZO "$WORK/$DMG_NAME"

hdiutil attach -quiet -readonly -nobrowse -noautoopen -mountpoint "$MOUNT" "$WORK/$DMG_NAME"
MOUNTED=1
bun "$ROOT_DIR/scripts/audit-release.ts" "$MOUNT/BeastQuest.app" || die "the app inside the image did not pass the release audit"
bun "$ROOT_DIR/scripts/personal-details.ts" check "$MOUNT" || die "the image did not pass the personal-details check"
hdiutil detach "$MOUNT" -quiet
MOUNTED=0

mv "$WORK/$DMG_NAME" "$OUT_DIR/$DMG_NAME"
(cd "$OUT_DIR" && shasum -a 256 "$DMG_NAME" > "$DMG_NAME.sha256")
echo "==> $OUT_DIR/$DMG_NAME"
echo "    sha256 $(cut -d' ' -f1 "$OUT_DIR/$DMG_NAME.sha256")"
