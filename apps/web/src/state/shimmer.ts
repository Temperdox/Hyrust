/// The title's rolling colours: pastel bands winding through text, at a
/// point `x`, `y` (pixels from the text's start), at `time` seconds; light
/// on a dark ground, deeper on a light one. The desktop app's
/// `kit::shimmer`, the same sums. Used by the title's name and the rail's
/// sideways "admin".
export function shimmer(px: number, py: number, time: number, dark: boolean): string {
  const x = px * 0.014;
  const y = py * 0.035;
  // the ground the colours lie on is bent by slower sines, so the bands wind
  const bend = 0.9 * Math.sin(x * 0.7 - time * 0.31 + y) + 0.5 * Math.sin(x * 1.9 + time * 0.47 - y * 1.6);
  const hue = (((time * 22 + (x + bend) * 95 + 40 * Math.sin(y * 2 + time * 0.8 + x)) % 360) + 360) % 360;
  return dark ? `hsl(${hue} 85% 80%)` : `hsl(${hue} 62% 42%)`;
}
