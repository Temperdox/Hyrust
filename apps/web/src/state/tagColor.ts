// A stable random hue per tag, so tags can be told apart at a glance. The
// hue comes from a hash of the text, nothing else. Hues near the status
// colours (red, orange, green, blue, violet) are pushed away so a tag chip
// never reads as a state. Lightness is left to CSS: dark colours in light
// mode, light colours in dark mode (`--tag-l`).

import type { CSSProperties } from "react";

const STATUS_HUES = [0, 35, 145, 212, 262];
const KEEP_AWAY = 20;

function hash(text: string): number {
  // FNV-1a, 32-bit.
  let h = 0x811c9dc5;
  for (let i = 0; i < text.length; i++) {
    h ^= text.charCodeAt(i);
    h = Math.imul(h, 0x01000193);
  }
  return h >>> 0;
}

function distance(a: number, b: number): number {
  const d = Math.abs(a - b) % 360;
  return d > 180 ? 360 - d : d;
}

export function tagHue(tag: string): number {
  let hue = hash(tag) % 360;
  for (const s of STATUS_HUES) {
    if (distance(hue, s) < KEEP_AWAY) {
      hue = (s + KEEP_AWAY + (hue >= s ? 0 : 180)) % 360;
    }
  }
  return hue;
}

/// Inline style for an element coloured by its tag.
export function tagStyle(tag: string): CSSProperties {
  return hueStyle(tagHue(tag));
}

export function hueStyle(hue: number): CSSProperties {
  return { "--tag-h": hue } as CSSProperties;
}

const NEIGHBOUR_GAP = 40;

/// Hues for tags shown side by side: each tag's own hue, nudged along until
/// it is clearly apart from the one before it (and still off the status
/// hues), so two neighbours never look alike.
export function distinctHues(tags: string[]): number[] {
  const out: number[] = [];
  for (const tag of tags) {
    let hue = tagHue(tag);
    const prev = out[out.length - 1];
    if (prev !== undefined) {
      let guard = 0;
      while (distance(hue, prev) < NEIGHBOUR_GAP && guard++ < 9) {
        hue = (hue + NEIGHBOUR_GAP) % 360;
        for (const s of STATUS_HUES) {
          if (distance(hue, s) < KEEP_AWAY) hue = (s + KEEP_AWAY) % 360;
        }
      }
    }
    out.push(hue);
  }
  return out;
}
