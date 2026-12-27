#!/usr/bin/env bash
# Local Linux policy and runner checks. No game or existing user data.
# BQ_TEST_DOTNET picks another .NET. Run it with Ubuntu's and with Microsoft's build.
set -euo pipefail
cd "$(dirname "$0")/.."
if [ -f bqenv.sh ]; then . ./bqenv.sh; fi
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
umask 077
root=$(mktemp -d)
trap 'rm -rf -- "$root"' EXIT
root=$(realpath "$root")
tests=bot/src/control/helper_sandbox/tests
uname -r
grep '^Seccomp' /proc/self/status
if grep -q '^Seccomp:[[:space:]]*[12]' /proc/self/status; then
    echo 'Existing seccomp filter detected. All results need an outside rerun.'
fi
mkdir "$root"/{src,private,cache,home,work,data,tmp,options}
mkdir "$root/tmp/protected"
printf 'decoy' >"$root/private/decoy"
cp "$root/private/decoy" "$root/cache/decoy"
cp "$tests/Sample.cs" "$root/src"
cc -std=c11 -D_GNU_SOURCE -Wall -Wextra -Werror "$tests/probe.c" -o "$root/probe"
nice -n 15 cargo test --locked -p grimlite_bot --lib control::helper_sandbox::
nice -n 15 cargo build --locked -p grimlite_bot --example linux-box-check
DOTNET_CLI_TELEMETRY_OPTOUT=1 DOTNET_PROCESSOR_COUNT=3 nice -n 15 "${BQ_TEST_DOTNET:-dotnet}" publish skua-runner/src/SkuaRunner -c Release -p:UseAppHost=false -o "$root/helper"
cd "$root"
check_box() { timeout 60 "$CARGO_TARGET_DIR/debug/examples/linux-box-check" "$1"; }
check_box native
check_box cold
test "$(cat data/result)" = ok
rm data/result
check_box compile | tee compiled
grep -F 'compiled into the cache' compiled
check_box compile | tee reused
grep -F 'is in the compile cache' reused
check_box options
check_box run | tee ran
grep -F "compiled script taken from the cache" ran
test "$(cat data/result)" = ok
touch data/wait
check_box stop
if check_box crash; then echo 'FAIL the crashed app came back'; exit 1; fi
sleep 1
if kill -0 "$(cat helper-pid)" 2>/dev/null; then echo 'FAIL the script outlived the app'; exit 1; fi
echo 'PASS the script ends with the app'
test "$(cat private/decoy)" = decoy
cmp private/decoy cache/decoy
echo 'PASS Linux helper checks'
