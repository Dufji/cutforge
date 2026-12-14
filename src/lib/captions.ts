// Phrase chunking and timing. Mirrors src-tauri/src/caption_render.rs so the
// preview shows exactly what the export renders.
import type { Word } from "./api";

export const MAX_WORDS = 4;
export const GAP_BREAK = 0.6;
export const HOLD = 0.5;

export type Chunk = [start: number, end: number];

export function chunkWords(words: Word[]): Chunk[] {
  const out: Chunk[] = [];
  let start = 0;
  for (let i = 1; i <= words.length; i++) {
    let split = i === words.length;
    if (!split) {
      const prev = words[i - 1];
      const w = words[i];
      split =
        i - start >= MAX_WORDS ||
        w.speaker !== prev.speaker ||
        w.start - prev.end > GAP_BREAK ||
        /[.?!]$/.test(prev.text);
    }
    if (split) {
      if (i > start) out.push([start, i]);
      start = i;
    }
  }
  return out;
}

function chunkEnd(words: Word[], chunks: Chunk[], i: number): number {
  const [, e] = chunks[i];
  const hold = words[e - 1].end + HOLD;
  const next = chunks[i + 1];
  return next ? Math.min(hold, words[next[0]].start) : hold;
}

/** The phrase on screen at time t and its active word, or null. */
export function activeAt(words: Word[], chunks: Chunk[], t: number): { chunk: Chunk; current: number } | null {
  for (let i = 0; i < chunks.length; i++) {
    const c = chunks[i];
    if (words[c[0]].start > t) return null;
    if (chunkEnd(words, chunks, i) > t) {
      let current = c[0];
      for (let k = c[1] - 1; k >= c[0]; k--) {
        if (words[k].start <= t) {
          current = k;
          break;
        }
      }
      return { chunk: c, current };
    }
  }
  return null;
}

/** Animation length (ms) and CSS easing for a smoothness value 0..100. */
export function motionTiming(smoothness: number): { ms: number; ease: string } {
  const s = Math.min(100, Math.max(0, smoothness)) / 100;
  return {
    ms: Math.round(70 + s * 260),
    ease: s > 0.5 ? "cubic-bezier(0.16, 1, 0.3, 1)" : "cubic-bezier(0.3, 0.7, 0.4, 1)",
  };
}
