# Hyrust's visual effects

Every animated or drawn-by-hand piece of the interface, each with what it
looks like, pseudocode, and the real code (taken from the source; file
paths given so the full versions can be read). The desktop app (egui,
`crates/hyrust-app`) draws them on the CPU as meshes or in a WGSL shader;
where the web app (`apps/web`) has the same effect, it uses the same
numbers.

| Effect | Where | File |
| --- | --- | --- |
| [The pixel look](#1-the-pixel-look-shared-by-every-row-animation) | all row animations | `kit/lightwave.rs`, `kit/effects.rs` |
| [`swell`: grow, then shrink](#2-swell-the-grow-then-shrink-rule) | all row animations | `kit/effects.rs` |
| [Lightwave](#3-lightwave-ambient-colour) | Experiments: ambient colour | `kit/lightwave.rs` |
| [Sonar echoes](#4-sonar-echoes-presence) | Experiments: presence | `kit/effects.rs` |
| [Rolling waves](#5-rolling-waves-messages) | Experiments: messages | `kit/effects.rs` |
| [Chladni figures, in red](#6-chladni-figures-in-red-a-locked-experiment) | Experiments: a locked one, pressed | `kit/effects.rs` |
| [Phyllotaxis bloom](#7-phyllotaxis-bloom-any-other-experiment) | Experiments: any other | `kit/effects.rs` |
| [Connect screen's square grid](#8-the-connect-screens-square-grid) | connection pages | `kit/backdrop.rs` (WGSL) |
| [Rolling title colours](#9-rolling-title-colours-shimmer) | title, rail's "admin" | `kit/chrome.rs`, `state/shimmer.ts` |
| [Spring bounce](#10-the-spring-bounce) | the rail's admin group | `kit/chrome.rs`, `RailGroup.tsx` |
| [Scroll fades and the sinking chevron](#11-scroll-fades-and-the-sinking-chevron) | the rail, the admin group | `kit/chrome.rs`, `styles.css` |
| [Notched counts](#12-notched-counts) | every button with a count | `kit/chrome.rs`, `Notched.tsx` |

---

## 1. The pixel look (shared by every row animation)

All the row animations share one look, so they belong together: a grid of
3 pt squares, each lit as a 2 pt square through a 4×4 ordered dither, with
a faint dot where the light *nearly* passes and a soft halo under both.
Colours come from a ring of seven hues, mixed in OKLab so blends stay
bright, and are cut to a few levels per channel through the same dither.

**Pseudocode**

```
grid: one light value (0..1) and one hue (place on the ring) per 3pt square

add(square, light, hue):
    light adds like light:   now = 1 - (1 - was) * (1 - light)
    hue leans to the stronger light

splat(point, sigma, light, hue):          # a soft round dot
    for each square near point:
        add(square, light * exp(-dist^2 / sigma^2), hue)

draw:
    for each square with light:
        skip it if it's outside the card's rounded corners
        lifted = light^0.65 * 1.15
        threshold = dither[x mod 4][y mod 4] (+ a little per-square noise)
        colour = ring_of_hues(hue) in OKLab, more saturated, whiter where brightest
        in dark mode: lift lightness (0.22 + 0.57 * L)
        quantise each channel to 5 levels, using the same dither offset
        if lifted >= threshold: a 2pt square
        else if lifted >= 0.06: a faint 1pt dot
        and a soft halo across the whole 3pt square where it isn't lit
```

**Code** (`crates/hyrust-app/src/kit/effects.rs`, `lightwave.rs`)

```rust
/// A grid square's place in the 4 by 4 ordered dither, 0 to 1.
pub(crate) fn place(x: i32, y: i32) -> f32 {
    const M: [u8; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
    f32::from(M[((x & 3) + 4 * (y & 3)) as usize]) / 16.0
}

/// The ring of hues at a place on it: each hue's share falls smoothly to
/// nothing one hue away.
pub(crate) fn ring_at(hues: &[Lab; 7], x: f32) -> Lab {
    let at = x.rem_euclid(1.0) * hues.len() as f32;
    let first = (at.floor() as usize).min(hues.len() - 1);
    let t = at - at.floor();
    mix3(hues[first], hues[(first + 1) % hues.len()], t * t * (3.0 - 2.0 * t))
}

/// Light at one square, adding as light does (never past full).
fn add(&mut self, i: usize, light: f32, hue: f32) {
    if light <= 0.0 {
        return;
    }
    let was = self.light[i];
    let now = 1.0 - (1.0 - was) * (1.0 - light.min(1.0));
    // the hue leans to whichever light is the stronger
    self.hue[i] = if was <= 0.0 { hue } else { self.hue[i] + (hue - self.hue[i]) * (light / (light + was)) };
    self.light[i] = now;
}

/// A soft round dot of light at `p`, `sigma` points across.
fn splat(&mut self, p: Pos2, sigma: f32, light: f32, hue: f32) {
    let reach = sigma * 2.6;
    // ... the squares within `reach` of p ...
    for r in r0..r1 {
        for c in c0..c1 {
            let d = self.centre(c, r) - p;
            let k = d.length_sq() / (sigma * sigma);
            self.add(r * self.cols + c, light * (-k).exp(), hue);
        }
    }
}

// in Grid::mesh, per lit square:
let lifted = if total > 0.004 { (total.powf(LIFT.0) * LIFT.1).min(1.0) } else { 0.0 };
let own = clamp01(place(cx, cy) + 0.03125 + (chance(cx, cy) - 0.5) * 0.1);
let on = lifted >= own * CUT.0 + CUT.1;
let mut lab = ring_at(&hues, self.hue[i]);
lab[1] *= 1.25;
lab[2] *= 1.25;
lab = mix3(lab, white, self.whiten * total.powi(3));
if dark {
    lab[0] = 0.22 + 0.57 * lab[0];
}
let rgb = from_lab(lab).map(|v| ((v * LEVELS + own).floor().min(LEVELS) / LEVELS * 255.0) as u8);
let halo = HALO * lifted * if on { 0.0 } else { 1.0 };
if halo > 0.004 {
    mesh.add_colored_rect(Rect::from_min_size(corner, vec2(PITCH, PITCH)), Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], (halo * 255.0) as u8));
}
if on {
    mesh.add_colored_rect(Rect::from_min_size(corner, vec2(CELL, CELL)), Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
} else if lifted >= LEAST {
    let at = corner + vec2((CELL - GHOST_SIZE) / 2.0, (CELL - GHOST_SIZE) / 2.0);
    mesh.add_colored_rect(Rect::from_min_size(at, vec2(GHOST_SIZE, GHOST_SIZE)), Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], (GHOST * 255.0) as u8));
}
```

The constants: `PITCH = 3`, `CELL = 2`, `LEVELS = 5`, `HALO = 0.22`,
`LIFT = (0.65, 1.15)`, `CUT = (0.92, 0.03)`, `GHOST = 0.16`,
`LEAST = 0.06`. The classic ring of hues:

```rust
pub(crate) const HUES: [[u8; 3]; 7] = [[128, 216, 238], [234, 102, 160], [255, 200, 24], [156, 160, 255], [255, 176, 124], [178, 44, 228], [126, 194, 255]];
```

---

## 2. `swell`: the grow-then-shrink rule

Every row animation is small as it leaves the switch, largest a little
before the middle of its run, and small again at the end. None of them
just fades out at full size. `swell` is the lightwave's own band
thickness, `g − g^2.5` over the eased way `g`, scaled so its peak is 1.
Every size in an animation (widths, radii, spread, reach) is multiplied
by it.

**Pseudocode**

```
swell(part):                 # part = 0..1 through the run
    g = 1 - (1 - part)^2     # eased way travelled
    raw = g - g^2.5          # 0 at both ends, one hump
    return raw / (its peak value)
```

**Code**

```rust
pub fn swell(part: f32) -> f32 {
    const EASE: f32 = 2.0;
    const STRETCH: f32 = 2.5;
    let g = 1.0 - (1.0 - clamp01(part)).powf(EASE);
    // the peak of g - g^p is where g^(p-1) = 1/p
    let top = (1.0 / STRETCH).powf(1.0 / (STRETCH - 1.0));
    let peak = top - top.powf(STRETCH);
    clamp01((g - g.powf(STRETCH)) / peak)
}
```

---

## 3. Lightwave (ambient colour)

The original, after a "lightwave" design-tool export. The switch's pill
charges (sparks hop in toward it), then grows into an arc that sweeps
across the card:

- **The band:** light on the arc and 78 pt ahead of it, trailing off
  behind in drifting lobes.
- **The edge:** where the arc has passed, light stays on the card's
  rounded edge, deep at seven drifting, breathing lumps. A second and a
  third arc follow behind and wipe it, so its tails chase the wave.
- **The colour:** a ring of hues runs along the arc and with time, with a
  warm fringe ahead, a violet one behind and a near-white core.
- **The sparks:** 60 pixels hop in while it charges, then fly out with
  the wave.

**Pseudocode**

```
charge for 0.5s:
    the pill glows faintly, sparks hop in to the switch from around it
travel for 3.6s:
    gone = 1 - (1 - part)^2                     # eased progress
    arc size = cap + (end - cap) * gone         # end = past the far corner
    the band behind thickens by (gone - gone^2.5): thickest midway
for each 3pt square:
    ahead = how far in front of the arc it is
            (distance from the switch, height counting 2.4x, so a low
             row's arc stays round; a "nose" pushes the middle forward;
             the arc sways along its length with two sines)
    band  = smooth(1 - ahead/78) ahead of it,
            behind: (1 - behind/(180 + thick) * lobes)^2.4
    edge  = near the rounded edge, once the arc has passed and before the
            clearing arc arrives: deep where the 7 lumps are
    colour: ring of hues by place along the arc + time,
            warm fringe at +18pt, violet at -50pt, white core at -5pt
    light it through the pixel look
```

**Code** (excerpt, `crates/hyrust-app/src/kit/lightwave.rs`)

```rust
/// How far ahead of an arc of `size` the point is, with the arc's sway
/// there; and the point's place along the arc.
fn arc(&self, p: Pos2) -> (f32, f32, f32) {
    let (dx, dy) = (p.x - self.centre.x, p.y - self.centre.y);
    let past = vec2((dx.abs() - self.straight).max(0.0), dy * self.bow);
    // the nose: half an ellipse across the card's height
    let u = (dy / self.half).abs().min(0.985);
    let reach = (past.length() + self.nose * (1.0 - (1.0 - u * u).sqrt())).max(0.001);
    let slope = (vec2(past.x, past.y * self.bow) / reach).length().max(0.001);
    let along = dy * ALONG;
    let sway = 0.6 * (along * 0.0105 + self.clock * 1.15).sin() + 0.4 * (along * 0.0205 - self.clock * 1.45 + 1.9).sin();
    (reach, slope, self.swell * sway)
}

fn ahead_of(arc: (f32, f32, f32), size: f32) -> f32 {
    (arc.0 - size) / arc.1 + arc.2
}

// the band on the arc
let mut band = 0.0;
if w.glow > 0.0 && ahead < BAND_AHEAD {
    band = if ahead >= 0.0 {
        smooth(1.0 - ahead / BAND_AHEAD)
    } else {
        // behind the arc it trails off in lobes that drift along it
        let lobe = 0.5 + 0.5 * (along * 0.0145 + t * 1.35).sin() * (along * 0.0072 - t * 0.75 + 1.1).cos();
        (1.0 - clamp01(-ahead / ((BAND_BEHIND + w.thick) * (0.6 + 0.7 * lobe)))).powf(2.4)
    };
    band *= w.glow * BAND_STRENGTH * (0.6 + 0.4 * (-within / BAND_DIMS_BY).exp());
}

/// A lump of colour on the edge at `clock`: where round the card, how
/// wide, how deep.
fn lump(k: usize, clock: f32) -> (f32, f32, f32) {
    let n = |i: f32| noise(200.0 + k as f32 * 5.9 + i * 2.3);
    let at = (k as f32 + 0.35 * n(1.0)) / LUMPS as f32 * TAU;
    let width = TAU / LUMPS as f32 * (0.2 + 0.25 * n(2.0));
    let depth = 0.2 + 2.6 * n(3.0);
    let drift = (n(4.0) * 2.0 - 1.0) * 0.17;
    let breath = 1.1 + 1.2 * n(5.0);
    (at + drift * clock, width, depth * (1.0 + 0.43 * (clock * breath * 1.6 + k as f32 * 2.4).sin()))
}
```

---

## 4. Sonar echoes (presence)

Ripples spread from the switch and from its mirror images above and below
the row, the way a sound bounces between two walls. The ripples cross and
beat into a moiré pattern. Voronoi noise and drifting sines warp the
distance, so the rings ripple and tear. They show only between a front
racing to the far end and a back that leaves late.

**Pseudocode**

```
sources = the switch, plus its reflections in the top and bottom edges
          (2 bounces each way, each 0.6x as loud)
front = far * (1 - (1-part)^3.6)          # races out
back  = far * that^9                      # leaves late
for each square:
    d = distance to the switch, height counted 3.5x (rings stay curved)
    warp = 22 * (voronoi - 0.5) + two drifting sines
    band = between back and front (soft edges, 34pt)
    sum  = Σ loudness * sin(2π (distance_to_source + warp - t*70) / 26)
    beat = 0.5 + 0.5 * sum / total loudness
    lit  = sharpen(beat * noise)
    light = lit * band * (brighter near the front) * swell^0.3
```

**Code**

```rust
fn pings(grid: &mut Grid, from: Pos2, t: f32) {
    let h = grid.rows as f32 * PITCH;
    let (top, bottom) = (grid.origin.y, grid.origin.y + h);
    let part = clamp01(t / PINGS_RUN);
    let grows = swell(part);
    let far = (from.x - grid.origin.x).hypot(h * ECHO_BOW) + ECHO_SOFT * 2.0;
    let front_g = 1.0 - (1.0 - part).powf(ECHO_EASE);
    let front = far * front_g;
    let back = far * front_g.powf(ECHO_LAG);
    // the switch and its mirror images in the top and bottom edges
    let mut sources = vec![(from.y, 1.0f32)];
    let mut loud = 1.0;
    for n in 1..=BOUNCES {
        loud *= BOUNCE_LOSS;
        let (mut up, mut down) = (from.y, from.y);
        for k in 0..n {
            if k % 2 == 0 { up = 2.0 * top - up; down = 2.0 * bottom - down; } else { up = 2.0 * bottom - up; down = 2.0 * top - down; }
        }
        sources.push((up, loud));
        sources.push((down, loud));
    }
    let total: f32 = sources.iter().map(|s| s.1).sum();
    for r in 0..grid.rows {
        for c in 0..grid.cols {
            let p = grid.centre(c, r);
            let d = (p.x - from.x).hypot((p.y - from.y) * ECHO_BOW);
            let v = cells(p.x * 0.03 + t * 0.4, p.y * 0.06, t * 1.5);
            let warp = WARP * (v - 0.5) + 6.0 * (p.y * 0.12 + p.x * 0.02 - t * 2.3).sin() + 4.0 * (p.x * 0.045 + t * 1.7).sin();
            let dw = d + warp;
            let band = ramp(back - ECHO_SOFT, back + ECHO_SOFT, dw) * (1.0 - ramp(front - ECHO_SOFT, front + ECHO_SOFT, dw));
            if band <= 0.001 {
                continue;
            }
            let mut sum = 0.0;
            for &(sy, loud) in &sources {
                let ds = (p.x - from.x).hypot((p.y - sy) * ECHO_BOW) + warp;
                sum += loud * (TAU * (ds - t * RIPPLE_SPEED) / RIPPLE).sin();
            }
            let beat = 0.5 + 0.5 * sum / total;
            let lit = smooth((beat * (0.65 + 0.7 * v) - 0.35) / 0.5);
            let near_front = 0.55 + 0.45 * ramp(back, front, dw);
            let light = lit * band * near_front * grows.powf(0.3);
            grid.add(r * grid.cols + c, light, dw * 0.0018 + beat * 0.3 + v * 0.25 - t * 0.15);
        }
    }
}
```

`PINGS_RUN = 4.4`, `RIPPLE = 26`, `RIPPLE_SPEED = 70`, `BOUNCES = 2`,
`BOUNCE_LOSS = 0.6`, `WARP = 22`, `ECHO_EASE = 3.6`, `ECHO_LAG = 9`,
`ECHO_SOFT = 34`, `ECHO_BOW = 3.5`.

### Voronoi noise (used by 4, 5 and 8)

```
cells(x, y, t):
    for the 3x3 cells around (x, y):
        each holds one point that drifts in a small circle over time
    return the distance to the nearest point
```

```rust
fn hash2(x: f32, y: f32) -> (f32, f32) {
    (fract((x * 127.1 + y * 311.7).sin() * 43758.547), fract((x * 269.5 + y * 183.3).sin() * 43758.547))
}

fn cells(x: f32, y: f32, t: f32) -> f32 {
    let (ix, iy, fx, fy) = (x.floor(), y.floor(), fract(x), fract(y));
    let mut best = 8.0f32;
    for dy in -1..=1 {
        for dx in -1..=1 {
            let (gx, gy) = (dx as f32, dy as f32);
            let (hx, hy) = hash2(ix + gx, iy + gy);
            let (ox, oy) = (0.5 + 0.5 * (t + TAU * hx).sin(), 0.5 + 0.5 * (t + TAU * hy).sin());
            let (rx, ry) = (gx + ox - fx, gy + oy - fy);
            best = best.min(rx * rx + ry * ry);
        }
    }
    best.sqrt()
}
```

---

## 5. Rolling waves (messages)

The connect screen's shimmering ground (section 8), drawn in the row's
pixels: swells of sines roll across the row, broken up by Voronoi noise
and bent by more sines, so the bands wind and fray. It shows inside a band
that stretches from the switch over nearly the whole row, then shrinks
away at the far end as its back catches up. Its height swells to the
row's full height midway.

**Pseudocode**

```
front = switch.x - way * (1 - (1-part)^4)     # races left
back  = switch.x - way * that^10              # leaves very late
half_height = row/2 * (0.25 + 0.85 * swell)
for each square:
    fray = 60 * (voronoi - 0.5)               # ragged ends
    inside = between back and front (with fray), within half_height
    (lit, v) = ground(square / 7, t * 1.6)    # the backdrop's waves
    light = smooth((lit - 0.18)/0.55) * inside * swell^0.3
```

**Code**

```rust
fn ground(x: f32, y: f32, t: f32) -> (f32, f32) {
    // they roll from the switch, right to left
    let along = -x * 0.8 + y * 0.6;
    let side = x * 0.6 + y * 0.8;
    let across = side + 5.0 * (along * 0.04 - t * 0.35).sin() + 2.5 * (along * 0.1 + t * 0.6 + 2.0).sin();
    let bend = 8.0 * (across * 0.045 + t * 0.4).sin() + 4.5 * (across * 0.11 - t * 0.7 + 1.7).sin() + 2.5 * (across * 0.23 + t * 1.1 + 4.1).sin() + 3.0 * (along * 0.05 + across * 0.03 + t * 0.3).sin();
    let v = cells((along + bend) * 0.13 - t * 0.5, across * 0.075, t * 1.3);
    let w = cells(along * 0.05 + 7.0, across * 0.04 - t * 0.2, t * 0.7);
    let phase = (along + bend) * 0.2 - t * 2.0 + 3.2 * v;
    let swell = 0.5 + 0.5 * (0.7 * phase.sin() + 0.3 * (phase * 1.7 + 2.0 * w).sin());
    (clamp01(0.5 * swell + 0.75 * v * (0.4 + 0.6 * swell) + 0.25 * w - 0.12), v)
}

fn waves(grid: &mut Grid, from: Pos2, t: f32) {
    let h = grid.rows as f32 * PITCH;
    let part = clamp01(t / WAVES_RUN);
    let left = grid.origin.x - FRAY - SOFT;
    let way = from.x - left;
    let front_g = 1.0 - (1.0 - part).powf(FRONT_EASE);
    let front = from.x - way * front_g;
    let back = from.x - way * front_g.powf(BACK_LAG);
    let grows = swell(part);
    let middle = grid.origin.y + h / 2.0;
    let half = h / 2.0 * (0.25 + 0.85 * grows);
    let roll = t * ROLL;
    for r in 0..grid.rows {
        for c in 0..grid.cols {
            let p = grid.centre(c, r);
            let (gx, gy) = (p.x / GROUND, p.y / GROUND);
            let fray = FRAY * (cells(gx * 0.18, gy * 0.18 + t * 0.6, t * 1.7) - 0.5);
            let x = p.x + fray;
            let inside_band = ramp(front - SOFT, front + SOFT, x) * (1.0 - ramp(back - SOFT, back + SOFT, x));
            let tall = 1.0 - ramp(half * 0.6, half, (p.y - middle).abs() + fray * 0.25);
            let mask = inside_band * tall;
            if mask <= 0.001 {
                continue;
            }
            let (lit, v) = ground(gx, gy, roll);
            let light = smooth((lit - 0.18) / 0.55) * mask * grows.powf(0.3);
            grid.add(r * grid.cols + c, light, p.x * 0.0012 + v * 0.35 - t * 0.12);
        }
    }
}
```

`WAVES_RUN = 4.4`, `FRONT_EASE = 4`, `BACK_LAG = 10`, `FRAY = 60`,
`SOFT = 26`, `GROUND = 7`, `ROLL = 1.6`.

---

## 6. Chladni figures, in red (a locked experiment)

The error animation, for a locked experiment's switch. Sand on a plate
that is bowed to a note gathers on the lines that stay still. For a square
plate where two vibration modes meet, those lines are where

```
f(u, v) = cos(nπu)·cos(mπv) − cos(mπu)·cos(nπv) = 0
```

The plate is the row, measured outward from the switch in row-heights, so
the figure comes out square and repeats along the row. The pitch `n`
slides up from 1.6 to 3.8 so the figure keeps breaking and re-forming,
with `m = n + 1.5`. Never `m = n`: the two modes would cancel everywhere
and the whole plate would light up. The plate buzzes with a fast tremble
that dies away, the way a refused press does. It is drawn in seven reds
instead of the usual hues.

**Pseudocode**

```
palette = blood, crimson, scarlet, ember, rose, wine, vermilion
reach = distance to the row's far end * (0.12 + 0.88 * swell)   # spreads, then draws back
n = 1.6 + 2.2 * smooth(part);  m = n + 1.5
buzz = 0.035 * exp(-2.2 t)
for each square:
    v = height in the row (0..1)
    u = distance from the switch in row-heights
        + buzz * sin(2π·14·t + 9v)            # the tremble
    along = distance from the switch / reach
    edge = soft start and end of the plate along the row
    f = cos(nπu)cos(mπv) - cos(mπu)cos(nπv)
    sand = exp(-(f / 0.17)^2)                 # bright where f ≈ 0
    glow = 0.12 * (1 - |f|)                   # faint where the plate moves
    light = (0.95 sand + glow) * edge * swell^0.4
    hue = along*0.55 + f*0.12 + t*0.08        # around the ring of reds
```

**Code**

```rust
static REDS: [[u8; 3]; 7] = [[150, 12, 28], [220, 22, 60], [255, 40, 18], [255, 96, 64], [238, 66, 96], [118, 8, 24], [255, 70, 36]];
const MODE: f32 = 1.6;
const SLIDE: f32 = 2.2;
const STEP: f32 = 1.5;
const SAND: f32 = 0.17;
const BUZZ: f32 = 0.035;
const BUZZ_HZ: f32 = 14.0;
const BUZZ_FADE: f32 = 2.2;

fn denied(grid: &mut Grid, from: Pos2, t: f32) {
    (grid.palette, grid.whiten) = (&REDS, 0.18);
    let h = grid.rows as f32 * PITCH;
    let top = grid.origin.y;
    let part = clamp01(t / DENIED_RUN);
    let grows = swell(part);
    let reach = (from.x - grid.origin.x) * (0.12 + 0.88 * grows) + PITCH;
    let n = MODE + SLIDE * smooth(part);
    let m = n + STEP;
    let buzz = BUZZ * (-t * BUZZ_FADE).exp();
    for r in 0..grid.rows {
        for c in 0..grid.cols {
            let p = grid.centre(c, r);
            let v = (p.y - top) / h;
            let u = (from.x - p.x) / h + buzz * (TAU * BUZZ_HZ * t + v * 9.0).sin() * (from.x - grid.origin.x) / h;
            let along = (from.x - p.x) / reach;
            let edge = ramp(-0.12, 0.0, along) * (1.0 - ramp(0.72, 1.0, along));
            if edge <= 0.001 {
                continue;
            }
            let pi = std::f32::consts::PI;
            let f = (n * pi * u).cos() * (m * pi * v).cos() - (m * pi * u).cos() * (n * pi * v).cos();
            let sand = (-(f / SAND).powi(2)).exp();
            let glow = 0.12 * (1.0 - f.abs().min(1.0));
            let light = (sand * 0.95 + glow) * edge * grows.powf(0.4);
            grid.add(r * grid.cols + c, light, along * 0.55 + f * 0.12 + t * 0.08);
        }
    }
}
```

It runs for 3 s. The switch stays off, and a toast says the feature is
not built yet.

---

## 7. Phyllotaxis bloom (any other experiment)

The sunflower's spiral. Seed `n` sits at radius `c·√n`, turned `n` golden
angles (137.5°), so no two seeds line up. The seeds come out from the
switch in order, the spiral drawn wide across the long, low row, and each
seed breathes.

**Pseudocode**

```
for seed n in 0..260:
    born = (n / 260) * 2s;  skip it if not born yet
    grown = ramp from born to born + 0.35s
    r = spread * sqrt(n) * (0.6 + 0.4 grown) * (0.25 + 0.75 swell)
    a = n * golden_angle + 0.35 t
    p = switch + (-r |cos a| * 3.4, r sin a)    # opens leftward, stretched wide
    breath = 0.75 + 0.25 sin(4t - 9 n/260)
    splat(p, size by grown and swell, light by swell, grown, breath)
```

**Code**

```rust
const BLOOM_RUN: f32 = 3.4;
const SEEDS: usize = 260;
const GOLDEN: f32 = 2.399_963;

fn bloom(grid: &mut Grid, from: Pos2, t: f32) {
    let h = grid.rows as f32 * PITCH;
    let spread = h * 0.11;
    let wide = 3.4;
    let grows = swell(t / BLOOM_RUN);
    for n in 0..SEEDS {
        let share = n as f32 / SEEDS as f32;
        let born = share * 2.0;
        if t < born {
            break;
        }
        let grown = ramp(born, born + 0.35, t);
        let r = spread * (n as f32).sqrt() * (0.6 + 0.4 * grown) * (0.25 + 0.75 * grows);
        let a = n as f32 * GOLDEN + t * 0.35;
        let p = from + vec2(-r * a.cos().abs() * wide, r * a.sin());
        let breath = 0.75 + 0.25 * (t * 4.0 - share * 9.0).sin();
        grid.splat(p, (1.4 + 1.8 * grown) * (0.4 + 0.6 * grows), grows.sqrt() * grown * breath * (1.0 - 0.45 * share), share * 1.4 + t * 0.12);
    }
}
```

---

## 8. The connect screen's square grid

The ground of the connection pages: a grid of small rounded squares
(22 pt apart, 9 pt across) that shimmers in waves and parts in a bubble
around the pointer. Plain Voronoi noise looked like circles, and plain
waves looked like lines, so it is waves broken up by Voronoi noise. Under
the pointer, the squares spread apart uniformly, furthest apart at the
pointer itself. Every square keeps its size; only where it is drawn
changes. It is a WGSL fragment shader.

**Pseudocode**

```
waves(cell, t):                          # 0 dark .. 1 lit
    along = cell · (0.8, 0.6);  side = cell · (-0.6, 0.8)
    across = side + two sines of `along`           # the crests snake
    bend = four sines of `across`                  # the ground winds
    v = voronoi((along + bend)*0.13 - 0.5t, across*0.075)   # long cells along crests
    w = voronoi(coarser)
    phase = (along + bend)*0.2 - 2t + 3.2v         # the noise pushes crests about
    swell = 0.5 + 0.5(0.7 sin(phase) + 0.3 sin(1.7 phase + 2w))
    return clamp(0.5 swell + 0.75 v (0.4 + 0.6 swell) + 0.25 w - 0.12)

pointer bubble:
    a square at rest r from the pointer is drawn at  r * (1 + 0.9 * (1 - r/210)^2)
    (beyond 210pt nothing moves)

per pixel:
    undo the push (4 fixed-point steps) to find which rest squares can land here
    for the 3x3 squares around that:
        position = pushed rest position
        lit = smoothstep(0.38, 0.9, waves(square id, t))
        lift = (1 - distance/210)^2 * how open the bubble is
        size grows a little with lit; rounded-box distance gives coverage
        colour = mix(resting, lit colour, 0.55 lit + 0.8 lift)
               * (0.22 + 0.43 lit + 0.35 lift)
    keep the brightest
```

**Code** (WGSL, `crates/hyrust-app/src/kit/backdrop.rs`)

```wgsl
fn sq_hash(p: vec2<f32>) -> vec2<f32> {
    let q = vec2<f32>(dot(p, vec2<f32>(127.1, 311.7)), dot(p, vec2<f32>(269.5, 183.3)));
    return fract(sin(q) * 43758.5453);
}

// Voronoi noise: how far the nearest of a field of drifting points is
fn sq_cells(x: vec2<f32>, t: f32) -> f32 {
    let i = floor(x);
    let f = fract(x);
    var best = 8.0;
    for (var dy = -1; dy <= 1; dy++) {
        for (var dx = -1; dx <= 1; dx++) {
            let g = vec2<f32>(f32(dx), f32(dy));
            let o = 0.5 + 0.5 * sin(vec2<f32>(t) + 6.2831853 * sq_hash(i + g));
            let r = g + o - f;
            best = min(best, dot(r, r));
        }
    }
    return sqrt(best);
}

fn sq_waves(x: vec2<f32>, t: f32) -> f32 {
    let way = vec2<f32>(0.8, 0.6);
    let along = dot(x, way);
    let side = dot(x, vec2<f32>(-0.6, 0.8));
    let across = side + 5.0 * sin(along * 0.04 - t * 0.35) + 2.5 * sin(along * 0.1 + t * 0.6 + 2.0);
    let bend = 8.0 * sin(across * 0.045 + t * 0.4) + 4.5 * sin(across * 0.11 - t * 0.7 + 1.7) + 2.5 * sin(across * 0.23 + t * 1.1 + 4.1) + 3.0 * sin(along * 0.05 + across * 0.03 + t * 0.3);
    let v = sq_cells(vec2<f32>((along + bend) * 0.13 - t * 0.5, across * 0.075), t * 1.3);
    let w = sq_cells(vec2<f32>(along * 0.05 + 7.0, across * 0.04 - t * 0.2), t * 0.7);
    let phase = (along + bend) * 0.2 - t * 2.0 + 3.2 * v;
    let swell = 0.5 + 0.5 * (0.7 * sin(phase) + 0.3 * sin(phase * 1.7 + 2.0 * w));
    return clamp(0.5 * swell + 0.75 * v * (0.4 + 0.6 * swell) + 0.25 * w - 0.12, 0.0, 1.0);
}

// how much further from the pointer something `r` away is drawn
fn sq_scale(r: f32) -> f32 {
    let k = 1.0 - min(r / u.c.w, 1.0);
    return 1.0 + u.d.z * u.c.z * k * k;
}

fn effect(p: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
    let pitch = u.d.x;
    let m = u.c.xy;
    // undo the push, near enough, to find the squares that can reach here
    var q = p;
    for (var n = 0; n < 4; n++) {
        q = m + (p - m) / sq_scale(length(q - m));
    }
    let origin = size() * 0.5;
    let near = round((q - origin) / pitch);
    var colour = vec4<f32>(0.0);
    for (var dy = -1; dy <= 1; dy++) {
        for (var dx = -1; dx <= 1; dx++) {
            let id = near + vec2<f32>(f32(dx), f32(dy));
            let rest = origin + id * pitch;
            let away = length(rest - m);
            let at = m + (rest - m) * sq_scale(away);
            let lit = smoothstep(0.38, 0.9, sq_waves(id, time() * u.d.w));
            let k = 1.0 - min(away / u.c.w, 1.0);
            let lift = k * k * u.c.z;
            let half = u.d.y * 0.5 * (0.72 + 0.28 * lit);
            let round_ = 2.0;
            let e = abs(p - at) - vec2<f32>(half - round_);
            let dist = length(max(e, vec2<f32>(0.0))) + min(max(e.x, e.y), 0.0) - round_;
            let cover = clamp(0.5 - dist * u.misc.y, 0.0, 1.0);
            let tone = mix(u.a, u.b, clamp(lit * 0.55 + lift * 0.8, 0.0, 1.0));
            colour = max(colour, tone * cover * (0.22 + 0.43 * lit + 0.35 * lift));
        }
    }
    return colour;
}
```

Uniforms: `a` is the resting colour and `b` the lit one; `c` is the
pointer's x and y, how open the bubble is (0 to 1, eased open and shut)
and its reach (210); `d` is the pitch (22), the side (9), the spread (0.9)
and the speed (0.45).

---

## 9. Rolling title colours (`shimmer`)

Pastel bands that wind through the letters of the server's name and the
rail's sideways "admin". Each letter gets the colour at its own position.
The hue moves with time and position, and the ground under it is bent by
slower sines, so the bands wind instead of marching in straight lines.

**Pseudocode**

```
x = px * 0.014;  y = py * 0.035
bend = 0.9 sin(0.7x - 0.31t + y) + 0.5 sin(1.9x + 0.47t - 1.6y)
hue  = 22t + 95(x + bend) + 40 sin(2y + 0.8t + x)    (mod 360)
dark ground:  hsl(hue, 85%, 80%)     light ground: hsl(hue, 62%, 42%)
```

**Code** (Rust, `kit/chrome.rs`)

```rust
pub fn shimmer(p: Vec2, time: f32, dark: bool) -> Color32 {
    let (x, y) = (p.x * 0.014, p.y * 0.035);
    // the ground the colours lie on is bent by slower sines, so the bands wind
    let bend = 0.9 * (x * 0.7 - time * 0.31 + y).sin() + 0.5 * (x * 1.9 + time * 0.47 - y * 1.6).sin();
    let hue = (time * 22.0 + (x + bend) * 95.0 + 40.0 * (y * 2.0 + time * 0.8 + x).sin()).rem_euclid(360.0);
    if dark { hsl(hue, 0.85, 0.80) } else { hsl(hue, 0.62, 0.42) }
}

/// CSS `hsl()`.
pub fn hsl(h: f32, s: f32, l: f32) -> Color32 {
    let a = s * l.min(1.0 - l);
    let f = |n: f32| {
        let k = (n + h / 30.0) % 12.0;
        let v = l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0);
        (v * 255.0).round() as u8
    };
    Color32::from_rgb(f(0.0), f(8.0), f(4.0))
}
```

**Code** (TypeScript, `apps/web/src/state/shimmer.ts`)

```ts
export function shimmer(px: number, py: number, time: number, dark: boolean): string {
  const x = px * 0.014;
  const y = py * 0.035;
  const bend = 0.9 * Math.sin(x * 0.7 - time * 0.31 + y) + 0.5 * Math.sin(x * 1.9 + time * 0.47 - y * 1.6);
  const hue = (((time * 22 + (x + bend) * 95 + 40 * Math.sin(y * 2 + time * 0.8 + x)) % 360) + 360) % 360;
  return dark ? `hsl(${hue} 85% 80%)` : `hsl(${hue} 62% 42%)`;
}
```

---

## 10. The spring bounce

When the rail's admin group folds open or shut, its foot overshoots a
little, once, and settles. This is the closed form of a damped spring
let go at 0: damping 0.55 (under 1, so it overshoots), stiffness 14,
treated as settled after 0.9 s.

**Pseudocode**

```
spring(t):
    if t <= 0: 0;   if t >= 0.9: 1
    ωd = ω sqrt(1 - ζ²)
    1 - e^(-ζωt) (cos(ωd t) + (ζω/ωd) sin(ωd t))
height = shut + (open - shut) * spring(time since pressed)
```

**Code** (Rust, `kit/chrome.rs`; the TypeScript in `RailGroup.tsx` is the
same)

```rust
const SPRING_ZETA: f32 = 0.55;
const SPRING_OMEGA: f32 = 14.0;
const SPRING_FOR: f32 = 0.9;

pub fn spring(t: f32) -> f32 {
    if t <= 0.0 {
        return 0.0;
    }
    if t >= SPRING_FOR {
        return 1.0;
    }
    let wd = SPRING_OMEGA * (1.0 - SPRING_ZETA * SPRING_ZETA).sqrt();
    let decay = (-SPRING_ZETA * SPRING_OMEGA * t).exp();
    1.0 - decay * ((wd * t).cos() + SPRING_ZETA * SPRING_OMEGA / wd * (wd * t).sin())
}
```

```ts
const ZETA = 0.55;
const OMEGA = 14;
const SETTLED = 0.9;

export function spring(t: number): number {
  if (t <= 0) return 0;
  if (t >= SETTLED) return 1;
  const wd = OMEGA * Math.sqrt(1 - ZETA * ZETA);
  const decay = Math.exp(-ZETA * OMEGA * t);
  return 1 - decay * (Math.cos(wd * t) + ((ZETA * OMEGA) / wd) * Math.sin(wd * t));
}
```

---

## 11. Scroll fades and the sinking chevron

Where a scrolled list has more above or below, its edge fades into the
ground behind it. At the bottom, a chevron softly sinks 2 px and back
every 1.6 s to say there is more. At the foot, the fade follows the box's
rounded corners, so it stays inside the border.

**Pseudocode**

```
above = scroll offset;  below = content height - offset - view height
if above > 1:  gradient over the top 18pt, ground colour -> transparent
if below > 1:  gradient over the bottom 30pt (rounded at the foot),
               transparent -> ground over the first 16pt, then solid
               chevron at bottom-11pt, sunk by 2 * (0.5 - 0.5 cos(2π t / 1.6))
               keep repainting (~30 fps) while it shows
```

**Code** (Rust, `kit/chrome.rs`)

```rust
pub fn scroll_fades<R>(painter: &egui::Painter, area: Rect, out: &egui::scroll_area::ScrollAreaOutput<R>, ground: Color32, foot: f32, now: f64) {
    let offset = out.state.clamped_offset().y;
    let (above, below) = (offset, out.content_size.y - offset - out.inner_rect.height());
    if above > 1.0 {
        let band = Rect::from_min_size(area.min, vec2(area.width(), 18.0));
        paint::gradient_by(painter, band, 0.0, |q| ground.gamma_multiply(1.0 - ((q.y - band.top()) / band.height()).clamp(0.0, 1.0)));
    }
    if below > 1.0 {
        let band = Rect::from_min_max(pos2(area.left(), area.bottom() - 30.0), area.max);
        paint::gradient_corners(painter, band, [0.0, 0.0, foot, foot], |q| {
            // solid over the chevron's ground, fading above it
            let k = ((q.y - band.top()) / 16.0).clamp(0.0, 1.0);
            ground.gamma_multiply(k)
        });
        let t = tokens(painter.ctx());
        let sink = 2.0 * (0.5 - 0.5 * (now * std::f64::consts::TAU / 1.6).cos()) as f32;
        icon::paint(painter, &icon::CHEVRON_DOWN, pos2(area.center().x, area.bottom() - 11.0 + sink), t.rail_text);
        painter.ctx().request_repaint_after(std::time::Duration::from_millis(33));
    }
}
```

**Code** (web: `RailGroup.tsx` sets the classes, `styles.css` does the
rest with a mask and a keyframe)

```ts
export function useScrollFades(ref: RefObject<HTMLElement | null>) {
  const update = useCallback(() => {
    const el = ref.current;
    if (!el) return;
    el.classList.toggle("more-above", el.scrollTop > 1);
    el.classList.toggle("more-below", el.scrollHeight - el.scrollTop - el.clientHeight > 1);
  }, [ref]);
  // ...called on scroll and by a ResizeObserver
}
```

```css
.more-below {
  mask-image: linear-gradient(to top, transparent, transparent 14px, #000 30px);
}
.more-above.more-below {
  mask-image: linear-gradient(to bottom, transparent, #000 18px, #000 calc(100% - 30px), transparent calc(100% - 14px));
}
.more-below + .more-hint {
  display: block;
  animation: more-hint-sink 1.6s ease-in-out infinite;
}
@keyframes more-hint-sink {
  0%, 100% { transform: translateY(0); }
  50% { transform: translateY(2px); }
}
@media (prefers-reduced-motion: reduce) {
  .more-below + .more-hint { animation: none; }
}
```

---

## 12. Notched counts

A count sits in a pill in a button's top-right corner, and the button's
box bends around it, a gap away, as if a bite were taken out of the
corner. The joins where the notch leaves the top and right edges are
rounded. Counts over 99 show as "99+" (three characters drop to a smaller
font). The box's shadow is clipped so none shows in the cut. egui only
fills convex shapes, so the desktop app fills the outline by
ear-clipping; the web draws the same path as a CSS `clip-path` and an
SVG line.

**Pseudocode**

```
BADGE = 10 (pill half-height), GAP = 3, IN = 10 (pill's right end's centre
from the top and right), JOIN = 6 (radius of the rounded joins)
r = BADGE + GAP                          # the notch's radius around each pill end
cr = (right - IN, top + IN)              # pill's right end centre
cl = cr - (pill length beyond a circle)  # pill's left end centre
reach = sqrt((r + JOIN)^2 - (IN - JOIN)^2)
f1 = (cl.x - reach, top + JOIN)          # the join on the top edge
f2 = (right - JOIN, cr.y + reach)        # the join on the right edge
outline, clockwise from the top-left:
    top-left corner -> along the top -> join f1 (turning down)
    -> around the pill's left end the long way (counter-clockwise)
    -> along under the pill -> up around its right end
    -> join f2 (turning down the right edge) -> bottom-right corner
    -> bottom-left corner -> back up
narrow box: the top-left corner gives way to f1; short box: the bottom-right to f2
compact(n) = n > 99 ? "99+" : n
```

**Code** (Rust, `kit/chrome.rs`)

```rust
pub fn notched_outline(rect: Rect, radius: f32, len: f32) -> Vec<egui::Pos2> {
    use std::f32::consts::{FRAC_PI_2, PI, TAU};
    let r = rect.shrink(0.5);
    let (l, t, rt, b) = (r.left(), r.top(), r.right(), r.bottom());
    let big = radius.min(r.width() / 2.0).min(r.height() / 2.0).max(0.0);
    let notch = NOTCH_BADGE + NOTCH_GAP;
    let f = NOTCH_JOIN;
    let cr = notch_centre(rect);
    let reach = ((notch + f).powi(2) - (NOTCH_IN - f).powi(2)).sqrt();
    let cl = pos2((cr.x - len.max(0.0)).max(l + f + reach), cr.y);
    let f1 = pos2(cl.x - reach, t + f);
    let f2 = pos2(rt - f, cr.y + reach);
    let angle = |from: egui::Pos2, to: egui::Pos2| (to.y - from.y).atan2(to.x - from.x);
    let mut out = Vec::with_capacity(128);
    let mut arc = |centre: egui::Pos2, radius: f32, from: f32, sweep: f32| {
        if radius <= 0.0 {
            out.push(centre);
            return;
        }
        let steps = ((sweep.abs() * radius / 2.0).ceil() as usize).clamp(4, 48);
        for i in 0..=steps {
            let a = from + sweep * i as f32 / steps as f32;
            out.push(centre + vec2(a.cos(), a.sin()) * radius);
        }
    };
    let cw = |from: f32, to: f32| (to - from).rem_euclid(TAU);
    let tl = big.min(f1.x - l).max(0.0);
    arc(pos2(l + tl, t + tl), tl, PI, FRAC_PI_2);
    let a1 = -FRAC_PI_2;
    arc(f1, f, a1, cw(a1, angle(f1, cl)));
    let n1 = angle(cl, f1);
    arc(cl, notch, n1, -(n1 - FRAC_PI_2).rem_euclid(TAU));
    let n2 = angle(cr, f2);
    arc(cr, notch, FRAC_PI_2, -(FRAC_PI_2 - n2).rem_euclid(TAU));
    let a2 = angle(f2, cr);
    arc(f2, f, a2, cw(a2, 0.0));
    let low = (b - f2.y).clamp(0.0, big);
    arc(pos2(rt - low, b - low), low, 0.0, FRAC_PI_2);
    arc(pos2(l + big, b - big), big, FRAC_PI_2, FRAC_PI_2);
    out.dedup_by(|a, b| a.distance(*b) < 1e-3);
    out
}
```

**Code** (TypeScript, `apps/web/src/components/Notched.tsx`: the same
shape as an SVG path)

```ts
export const BADGE = 10;
export const NOTCH_GAP = 3;
export const NOTCH_IN = 10;
export const JOIN = 6;

export function notchPath(w: number, h: number, corner: number, len: number | null): string {
  const o = 0.5;
  const R = Math.max(0, Math.min(corner, w / 2, h / 2));
  const L = o, T = o, Rt = w - o, B = h - o;
  const n = (v: number) => v.toFixed(2);
  // (len === null: a plain rounded rectangle)
  const r = BADGE + NOTCH_GAP;
  const f = JOIN;
  const cy = NOTCH_IN;
  const cr = w - NOTCH_IN;
  const reach = Math.sqrt((r + f) ** 2 - (NOTCH_IN - f) ** 2);
  const cl = Math.max(cr - Math.max(0, len ?? 0), L + f + reach);
  const f1 = { x: cl - reach, y: T + f };
  const f2 = { x: Rt - f, y: cy + reach };
  const touch = (c: { x: number; y: number }, to: { x: number; y: number }) => {
    const dx = to.x - c.x;
    const dy = to.y - c.y;
    const d = Math.hypot(dx, dy);
    return { x: c.x + (dx / d) * f, y: c.y + (dy / d) * f };
  };
  const t1 = touch(f1, { x: cl, y: cy });
  const t2 = touch(f2, { x: cr, y: cy });
  const tl = Math.max(0, Math.min(R, f1.x - L));
  const low = Math.max(0, Math.min(R, B - f2.y));
  return (
    `M${L + tl},${T} L${n(f1.x)},${T} A${f},${f} 0 0 1 ${n(t1.x)},${n(t1.y)} ` +
    `A${r},${r} 0 0 0 ${n(cl)},${n(cy + r)} L${n(cr)},${n(cy + r)} A${r},${r} 0 0 0 ${n(t2.x)},${n(t2.y)} ` +
    `A${f},${f} 0 0 1 ${Rt},${n(f2.y)} L${Rt},${n(B - low)} A${low},${low} 0 0 1 ${n(Rt - low)},${B} ` +
    `L${L + R},${B} A${R},${R} 0 0 1 ${L},${B - R} L${L},${T + tl} A${tl},${tl} 0 0 1 ${L + tl},${T} Z`
  );
}
```

---

## Seeing them

The row animations can be drawn to pictures without running the app: six
moments of each, down one image.

```sh
mkdir <a new folder>
HYRUST_EFFECT_FRAMES="<that folder>" cargo test -q -p hyrust-app effect_frames -- --ignored
```

In the app, the Experiments page (the beaker on the rail) plays them when
an experiment is switched on. Switching it off and on again replays it;
pressing a locked one plays the red Chladni figures.
