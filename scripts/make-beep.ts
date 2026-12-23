/**
 * Makes BeastQuest's alert sound, `bot/assets/beep.wav`, from nothing but the numbers below, so
 * where it comes from is plain: two soft notes, the second higher, each a sine with a quieter
 * octave on top.
 *
 *   bun scripts/make-beep.ts          writes the file
 *   bun scripts/make-beep.ts --check  fails if the committed file is not what this script makes
 */
import { join } from "node:path";

export const BEEP_PATH = join(import.meta.dir, "..", "bot/assets/beep.wav");

const RATE = 44_100;
/** Each note's pitch in Hz and length in seconds. */
const NOTES = [
  { hz: 660, seconds: 0.07 },
  { hz: 990, seconds: 0.09 },
] as const;
/** How much of the octave above is mixed in, against 1 for the note itself. */
const OCTAVE = 0.2;
/** The loudest a sample may be, against 1 for full scale. */
const PEAK = 0.5;
/** Each note fades in and out over this many seconds, so it starts and ends without a click. */
const FADE = 0.006;

/** The sound as 16-bit samples. */
export function beepSamples(): Int16Array {
  const wave: number[] = [];
  for (const { hz, seconds } of NOTES) {
    const count = Math.round(RATE * seconds);
    for (let i = 0; i < count; i++) {
      const turn = (2 * Math.PI * hz * i) / RATE;
      const edge = Math.min(1, i / (RATE * FADE), (count - 1 - i) / (RATE * FADE));
      wave.push((Math.sin(turn) + OCTAVE * Math.sin(2 * turn)) * edge);
    }
  }
  const loudest = wave.reduce((most, x) => Math.max(most, Math.abs(x)), 0);
  return Int16Array.from(wave, (x) => Math.round((x / loudest) * PEAK * 32_767));
}

/** The sound as a WAV file: PCM, one channel, 16 bits. */
export function beepWav(): Uint8Array {
  const samples = beepSamples();
  const size = samples.length * 2;
  const out = new DataView(new ArrayBuffer(44 + size));
  const text = (at: number, s: string) => [...s].forEach((c, i) => out.setUint8(at + i, c.charCodeAt(0)));
  text(0, "RIFF");
  out.setUint32(4, 36 + size, true);
  text(8, "WAVEfmt ");
  out.setUint32(16, 16, true);
  out.setUint16(20, 1, true); // PCM
  out.setUint16(22, 1, true); // one channel
  out.setUint32(24, RATE, true);
  out.setUint32(28, RATE * 2, true);
  out.setUint16(32, 2, true);
  out.setUint16(34, 16, true);
  text(36, "data");
  out.setUint32(40, size, true);
  samples.forEach((s, i) => out.setInt16(44 + i * 2, s, true));
  return new Uint8Array(out.buffer);
}

/** Whether the committed file is exactly what this script makes. */
export async function beepIsCurrent(): Promise<boolean> {
  const committed = new Uint8Array(await Bun.file(BEEP_PATH).arrayBuffer());
  return Buffer.from(committed).equals(Buffer.from(beepWav()));
}

if (import.meta.main) {
  if (process.argv.includes("--check")) {
    const current = await beepIsCurrent();
    console.log(current ? "bot/assets/beep.wav is what this script makes" : "bot/assets/beep.wav is not what this script makes; run bun scripts/make-beep.ts");
    process.exit(current ? 0 : 1);
  }
  await Bun.write(BEEP_PATH, beepWav());
  console.log(`wrote bot/assets/beep.wav (${beepWav().length} bytes)`);
}
