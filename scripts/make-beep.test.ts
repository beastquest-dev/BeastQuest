import { expect, test } from "bun:test";
import { beepIsCurrent, beepSamples } from "./make-beep.ts";

test("the committed alert sound is the one the script makes", async () => {
  expect(await beepIsCurrent()).toBe(true);
});

test("the alert sound is short, clear and never clips", () => {
  const samples = [...beepSamples()].map((s) => s / 32_767);
  expect(samples.length / 44_100).toBeCloseTo(0.16, 3);
  const peak = Math.max(...samples.map(Math.abs));
  expect(peak).toBeLessThan(0.51);
  const loudness = Math.sqrt(samples.reduce((sum, x) => sum + x * x, 0) / samples.length);
  // The sound it replaces measured 0.298.
  expect(loudness).toBeGreaterThan(0.27);
  expect(loudness).toBeLessThan(0.33);
  // It starts and ends at silence, so there is no click.
  expect(samples[0]).toBeCloseTo(0, 5);
  expect(samples.at(-1)).toBeCloseTo(0, 5);
});
