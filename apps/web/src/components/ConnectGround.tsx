import { useEffect, useRef } from "react";

/// The ground of the connect page, as the desktop app's (`kit/backdrop.rs`,
/// whose shader this is, near enough line for line): a grid of small
/// squares that shimmers in waves broken up by Voronoi noise, and parts in
/// a bubble around the pointer, the squares furthest apart at the pointer.
/// A square at rest `r` from the pointer is drawn at
/// `r * (1 + SPREAD * (1 - r / REACH)^2)`. Without WebGL it draws nothing
/// and the plain ground shows.

const PITCH = 22;
const SIDE = 9;
const REACH = 210;
const SPREAD = 0.9;
const SPEED = 0.45;

const FRAGMENT = `
precision highp float;
uniform vec2 size;
uniform float dpr;
uniform float time;
uniform vec4 c;
uniform vec4 a;
uniform vec4 b;

vec2 sq_hash(vec2 p) {
  vec2 q = vec2(dot(p, vec2(127.1, 311.7)), dot(p, vec2(269.5, 183.3)));
  return fract(sin(q) * 43758.5453);
}

float sq_cells(vec2 x, float t) {
  vec2 i = floor(x);
  vec2 f = fract(x);
  float best = 8.0;
  for (int dy = -1; dy <= 1; dy++) {
    for (int dx = -1; dx <= 1; dx++) {
      vec2 g = vec2(float(dx), float(dy));
      vec2 o = 0.5 + 0.5 * sin(vec2(t) + 6.2831853 * sq_hash(i + g));
      vec2 r = g + o - f;
      best = min(best, dot(r, r));
    }
  }
  return sqrt(best);
}

float sq_waves(vec2 x, float t) {
  vec2 way = vec2(0.8, 0.6);
  float along = dot(x, way);
  float side = dot(x, vec2(-0.6, 0.8));
  float across = side + 5.0 * sin(along * 0.04 - t * 0.35) + 2.5 * sin(along * 0.1 + t * 0.6 + 2.0);
  float bend = 8.0 * sin(across * 0.045 + t * 0.4) + 4.5 * sin(across * 0.11 - t * 0.7 + 1.7) + 2.5 * sin(across * 0.23 + t * 1.1 + 4.1) + 3.0 * sin(along * 0.05 + across * 0.03 + t * 0.3);
  float v = sq_cells(vec2((along + bend) * 0.13 - t * 0.5, across * 0.075), t * 1.3);
  float w = sq_cells(vec2(along * 0.05 + 7.0, across * 0.04 - t * 0.2), t * 0.7);
  float phase = (along + bend) * 0.2 - t * 2.0 + 3.2 * v;
  float swell = 0.5 + 0.5 * (0.7 * sin(phase) + 0.3 * sin(phase * 1.7 + 2.0 * w));
  return clamp(0.5 * swell + 0.75 * v * (0.4 + 0.6 * swell) + 0.25 * w - 0.12, 0.0, 1.0);
}

float sq_scale(float r) {
  float k = 1.0 - min(r / c.w, 1.0);
  return 1.0 + ${SPREAD.toFixed(2)} * c.z * k * k;
}

void main() {
  vec2 p = vec2(gl_FragCoord.x, size.y * dpr - gl_FragCoord.y) / dpr;
  vec2 m = c.xy;
  vec2 q = p;
  for (int n = 0; n < 4; n++) {
    q = m + (p - m) / sq_scale(length(q - m));
  }
  vec2 origin = size * 0.5;
  vec2 near = floor((q - origin) / ${PITCH.toFixed(1)} + 0.5);
  vec4 colour = vec4(0.0);
  for (int dy = -1; dy <= 1; dy++) {
    for (int dx = -1; dx <= 1; dx++) {
      vec2 id = near + vec2(float(dx), float(dy));
      vec2 rest = origin + id * ${PITCH.toFixed(1)};
      float away = length(rest - m);
      vec2 at = m + (rest - m) * sq_scale(away);
      float lit = smoothstep(0.38, 0.9, sq_waves(id, time * ${SPEED.toFixed(2)}));
      float k = 1.0 - min(away / c.w, 1.0);
      float lift = k * k * c.z;
      float half_ = ${SIDE.toFixed(1)} * 0.5 * (0.72 + 0.28 * lit);
      float round_ = 2.0;
      vec2 e = abs(p - at) - vec2(half_ - round_);
      float dist = length(max(e, vec2(0.0))) + min(max(e.x, e.y), 0.0) - round_;
      float cover = clamp(0.5 - dist * dpr, 0.0, 1.0);
      vec4 tone = mix(a, b, clamp(lit * 0.55 + lift * 0.8, 0.0, 1.0));
      colour = max(colour, tone * cover * (0.22 + 0.43 * lit + 0.35 * lift));
    }
  }
  gl_FragColor = colour;
}`;

const VERTEX = `attribute vec2 pos; void main() { gl_Position = vec4(pos, 0.0, 1.0); }`;

/// A CSS colour (a variable's value) as linear-free 0..1 RGBA.
function rgba(css: string): [number, number, number, number] {
  const probe = document.createElement("span");
  probe.style.color = css;
  document.body.appendChild(probe);
  const got = getComputedStyle(probe).color;
  probe.remove();
  const n = got.match(/[\d.]+/g)?.map(Number) ?? [0, 0, 0];
  return [n[0] / 255, n[1] / 255, n[2] / 255, n[3] ?? 1];
}

export default function ConnectGround() {
  const canvas = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    const el = canvas.current;
    const gl = el?.getContext("webgl", { premultipliedAlpha: true, alpha: true, antialias: false });
    if (!el || !gl) return;
    const shader = (kind: number, src: string) => {
      const s = gl.createShader(kind)!;
      gl.shaderSource(s, src);
      gl.compileShader(s);
      return s;
    };
    const prog = gl.createProgram()!;
    gl.attachShader(prog, shader(gl.VERTEX_SHADER, VERTEX));
    gl.attachShader(prog, shader(gl.FRAGMENT_SHADER, FRAGMENT));
    gl.linkProgram(prog);
    if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) return;
    gl.useProgram(prog);
    const buf = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, buf);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW);
    const pos = gl.getAttribLocation(prog, "pos");
    gl.enableVertexAttribArray(pos);
    gl.vertexAttribPointer(pos, 2, gl.FLOAT, false, 0, 0);
    const u = (n: string) => gl.getUniformLocation(prog, n);
    const [uSize, uDpr, uTime, uC, uA, uB] = ["size", "dpr", "time", "c", "a", "b"].map(u);
    // the resting squares in the strong line colour, the lit ones in the accent
    const colours = () => {
      const s = getComputedStyle(document.documentElement);
      gl.uniform4fv(uA, rgba(s.getPropertyValue("--line-strong").trim() || "#4b4e66"));
      gl.uniform4fv(uB, rgba(s.getPropertyValue("--accent").trim() || "#ff4f93"));
    };
    colours();
    const still = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    let pointer: { x: number; y: number } | null = null;
    let at = { x: window.innerWidth / 2, y: window.innerHeight / 2 };
    let open = 0;
    let last = performance.now();
    const move = (e: PointerEvent) => {
      pointer = { x: e.clientX, y: e.clientY };
      at = pointer;
    };
    const leave = () => (pointer = null);
    window.addEventListener("pointermove", move);
    document.addEventListener("pointerleave", leave);
    let frame = 0;
    const draw = (now: number) => {
      frame = requestAnimationFrame(draw);
      const dpr = window.devicePixelRatio || 1;
      const w = el.clientWidth;
      const h = el.clientHeight;
      if (el.width !== Math.round(w * dpr) || el.height !== Math.round(h * dpr)) {
        el.width = Math.round(w * dpr);
        el.height = Math.round(h * dpr);
        colours();
      }
      // the bubble opens and closes over 0.3 s
      const dt = (now - last) / 1000;
      last = now;
      open = Math.min(1, Math.max(0, open + (pointer ? dt : -dt) / 0.3));
      gl.viewport(0, 0, el.width, el.height);
      gl.uniform2f(uSize, w, h);
      gl.uniform1f(uDpr, dpr);
      gl.uniform1f(uTime, still ? 0 : now / 1000);
      gl.uniform4f(uC, at.x, at.y, open, REACH);
      gl.clearColor(0, 0, 0, 0);
      gl.clear(gl.COLOR_BUFFER_BIT);
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    };
    frame = requestAnimationFrame(draw);
    return () => {
      cancelAnimationFrame(frame);
      window.removeEventListener("pointermove", move);
      document.removeEventListener("pointerleave", leave);
    };
  }, []);
  return <canvas ref={canvas} className="connect-ground" aria-hidden="true" />;
}
