import { readFileSync, writeFileSync } from "node:fs";
import { Watch } from "./watch.ts";

const log = (line: string) => console.log(`${new Date().toISOString()} ${line}`);
const EVERY = 5 * 60_000;
const config = JSON.parse(readFileSync("/config/config.json", "utf8")) as { repo: string; channelId: string; site: string };
const watch = new Watch({
  ...config,
  token: readFileSync("/config/token", "utf8").trim(),
  stateFile: "/data/releases.json",
  banner: new Uint8Array(readFileSync(new URL("../art/banner.png", import.meta.url))),
  log,
});
process.on("SIGTERM", () => process.exit(0));
process.on("SIGINT", () => process.exit(0));
log(`Watching ${config.repo}.`);
let failures = 0;
for (;;) {
  try {
    await watch.look();
    if (failures > 0) log("Working again.");
    failures = 0;
    writeFileSync("/tmp/alive", "");
  } catch (e) {
    failures++;
    log(`${e instanceof Error ? e.message : "Failed."} Trying again later.`);
  }
  await Bun.sleep(Math.min(60 * 60_000, EVERY * 2 ** Math.min(failures, 4)));
}
