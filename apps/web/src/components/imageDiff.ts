import { useEffect, useState } from "react";

/// Where two pictures of the same thing differ, as a red overlay for each:
/// a place is marked on the picture that has more going on there (drawn
/// lines, text, a watermark the other lacks), and on both when neither
/// does. Worked out in the browser on small copies, so it costs nothing on
/// the server and shows what is there, not every compression speck.
export type Differences = { a: string; b: string; share: number };

const LONG = 420;
const RED = [255, 45, 70, 150];

async function bitmap(url: string, signal: AbortSignal): Promise<ImageBitmap> {
  const res = await fetch(url, { signal });
  if (!res.ok) throw new Error(`could not read the picture (${res.status})`);
  return createImageBitmap(await res.blob());
}

function pixels(img: ImageBitmap, w: number, h: number): Uint8ClampedArray {
  const c = document.createElement("canvas");
  c.width = w;
  c.height = h;
  const g = c.getContext("2d", { willReadFrequently: true })!;
  g.imageSmoothingQuality = "high";
  g.drawImage(img, 0, 0, w, h);
  return g.getImageData(0, 0, w, h).data;
}

/// The sum of `v` over the square of side 2r+1 around each cell.
function boxSum(v: Float32Array, w: number, h: number, r: number): Float32Array {
  const across = new Float32Array(v.length);
  const out = new Float32Array(v.length);
  for (let y = 0; y < h; y++) {
    let run = 0;
    for (let x = -r; x < w; x++) {
      if (x + r < w) run += v[y * w + x + r];
      if (x - r - 1 >= 0) run -= v[y * w + x - r - 1];
      if (x >= 0) across[y * w + x] = run;
    }
  }
  for (let x = 0; x < w; x++) {
    let run = 0;
    for (let y = -r; y < h; y++) {
      if (y + r < h) run += across[(y + r) * w + x];
      if (y - r - 1 >= 0) run -= across[(y - r - 1) * w + x];
      if (y >= 0) out[y * w + x] = run;
    }
  }
  return out;
}

/// How busy the picture is at each cell: the change to the next cell
/// across and down.
function detail(p: Uint8ClampedArray, w: number, h: number): Float32Array {
  const grey = new Float32Array(w * h);
  for (let i = 0; i < w * h; i++) grey[i] = 0.3 * p[i * 4] + 0.59 * p[i * 4 + 1] + 0.11 * p[i * 4 + 2];
  const out = new Float32Array(w * h);
  for (let y = 0; y < h - 1; y++) for (let x = 0; x < w - 1; x++) out[y * w + x] = Math.abs(grey[y * w + x] - grey[y * w + x + 1]) + Math.abs(grey[y * w + x] - grey[(y + 1) * w + x]);
  return out;
}

function overlay(mark: Uint8Array, w: number, h: number, outW: number, outH: number): string {
  const c = document.createElement("canvas");
  c.width = w;
  c.height = h;
  const g = c.getContext("2d")!;
  const img = g.createImageData(w, h);
  for (let i = 0; i < w * h; i++) if (mark[i]) img.data.set(RED, i * 4);
  g.putImageData(img, 0, 0);
  if (outW === w && outH === h) return c.toDataURL("image/png");
  // the other picture's own shape, so the overlay sits on it exactly
  const o = document.createElement("canvas");
  o.width = outW;
  o.height = outH;
  o.getContext("2d")!.drawImage(c, 0, 0, outW, outH);
  return o.toDataURL("image/png");
}

export async function differences(aUrl: string, bUrl: string, signal: AbortSignal): Promise<Differences> {
  const [a, b] = await Promise.all([bitmap(aUrl, signal), bitmap(bUrl, signal)]);
  const k = LONG / Math.max(a.width, a.height);
  const w = Math.max(8, Math.round(a.width * k));
  const h = Math.max(8, Math.round(a.height * k));
  const [pa, pb] = [pixels(a, w, h), pixels(b, w, h)];
  const n = w * h;
  const apart = new Float32Array(n);
  for (let i = 0; i < n; i++) {
    const j = i * 4;
    apart[i] = Math.max(Math.abs(pa[j] - pb[j]), Math.abs(pa[j + 1] - pb[j + 1]), Math.abs(pa[j + 2] - pb[j + 2]));
  }
  // A place differs when its neighbourhood does: one speck is not a difference.
  const near = boxSum(apart, w, h, 1);
  const differs = new Float32Array(n);
  let count = 0;
  for (let i = 0; i < n; i++)
    if (near[i] / 9 >= 30) {
      differs[i] = 1;
      count++;
    }
  // grown a little, so a thin line is still seen
  const grown = boxSum(differs, w, h, 2);
  const [da, db] = [boxSum(detail(pa, w, h), w, h, 4), boxSum(detail(pb, w, h), w, h, 4)];
  const [ma, mb] = [new Uint8Array(n), new Uint8Array(n)];
  for (let i = 0; i < n; i++) {
    if (grown[i] < 2) continue;
    // marked where there is more to see; on both when it is much the same
    if (da[i] >= db[i] * 0.95) ma[i] = 1;
    if (db[i] >= da[i] * 0.95) mb[i] = 1;
  }
  const bh = Math.max(8, Math.round((w * b.height) / b.width));
  a.close();
  b.close();
  return { a: overlay(ma, w, h, w, h), b: overlay(mb, w, h, w, bh), share: count / n };
}

/// The differences of a pair while `on`; null until they are worked out.
export function useDifferences(on: boolean, aUrl: string | null, bUrl: string | null): { found: Differences | null; error: string | null } {
  const [found, setFound] = useState<Differences | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    setFound(null);
    setError(null);
    if (!on || !aUrl || !bUrl) return;
    const stop = new AbortController();
    differences(aUrl, bUrl, stop.signal)
      .then((d) => !stop.signal.aborted && setFound(d))
      .catch((e) => !stop.signal.aborted && setError(String((e && e.message) || e)));
    return () => stop.abort();
  }, [on, aUrl, bUrl]);
  return { found, error };
}
