// A release run that fails its audit must leave no file from an earlier run behind.
import { afterAll, expect, test } from "bun:test";
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const tmp = mkdtempSync(join(tmpdir(), "bq-leftovers-"));
afterAll(() => rmSync(tmp, { recursive: true, force: true }));

/** A folder with a version 1.2 app bundle and a `bun` that fails every run. */
function setUp(name: string) {
  const root = join(tmp, name);
  const out = join(root, "out");
  const app = join(out, "BeastQuest.app");
  for (const dir of [join(app, "Contents"), join(root, "scripts"), join(root, "bin")]) mkdirSync(dir, { recursive: true });
  writeFileSync(
    join(app, "Contents/Info.plist"),
    '<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>CFBundleShortVersionString</key><string>1.2</string></dict></plist>',
  );
  writeFileSync(join(root, "bin/bun"), "#!/bin/sh\nexit 1\n");
  chmodSync(join(root, "bin/bun"), 0o755);
  const put = (files: string[]) => files.forEach((file) => writeFileSync(join(out, file), "old"));
  const env = { ...process.env, PATH: `${join(root, "bin")}:/usr/bin:/bin` };
  return { root, out, app, put, env };
}

test("a disk image from an earlier run is gone after a failed audit", () => {
  const { root, out, app, put, env } = setUp("dmg");
  const own = ["BeastQuest-1.2-arm64.dmg", "BeastQuest-1.2-arm64.dmg.sha256"];
  const others = ["BeastQuest-1.1-arm64.dmg", "BeastQuest-1.2-mac.zip"];
  put([...own, ...others]);
  const script = join(root, "scripts/make-dmg.sh");
  copyFileSync(join(import.meta.dir, "make-dmg.sh"), script);

  const run = Bun.spawnSync(["/bin/bash", script, app], { env });

  expect(run.exitCode).not.toBe(0);
  expect(run.stderr.toString()).toContain("release audit");
  expect(own.filter((file) => existsSync(join(out, file)))).toEqual([]);
  expect(others.filter((file) => existsSync(join(out, file)))).toEqual(others);
});

test("a ZIP, checksums and audit report from an earlier run are gone after a failed audit", () => {
  const { root, out, app, put, env } = setUp("zip");
  const own = [
    "BeastQuest-1.2-mac.zip",
    "BeastQuest-1.2-mac.zip.sha256",
    "BeastQuest-1.2-mac.zip.partial",
    "BeastQuest.app.audit.txt",
    "BeastQuest.app.sha256",
  ];
  const others = ["BeastQuest-1.2-arm64.dmg"];
  put([...own, ...others]);
  // The script's release block on its own: the rest of it compiles and signs the app.
  const source = readFileSync(join(import.meta.dir, "build-macos-app.sh"), "utf8");
  const block = source.slice(source.indexOf("# A release build must pass"), source.indexOf('echo "==> Ready:'));
  expect(block).toContain("audit-release.ts");
  const script = join(root, "scripts/block.sh");
  writeFileSync(script, `set -euo pipefail\n${block}`);

  const run = Bun.spawnSync(["/bin/bash", script], {
    env: { ...env, PROFILE: "release", ROOT_DIR: root, APP_NAME: "BeastQuest", BUNDLE_DIR: app, CONTENTS_DIR: join(app, "Contents") },
  });

  expect(run.exitCode).not.toBe(0);
  expect(run.stderr.toString()).toContain("release audit failed");
  expect(own.filter((file) => existsSync(join(out, file)))).toEqual([]);
  expect(others.filter((file) => existsSync(join(out, file)))).toEqual(others);
});
