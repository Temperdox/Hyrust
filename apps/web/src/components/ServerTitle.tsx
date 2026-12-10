import { useEffect, useRef } from "react";

/// The title box's words: the server's name (its host, as the desktop app
/// names a connection that has no name of its own), each letter in
/// pastel colours rolling through in waves while connected, as the
/// connection page's ground shimmers; red while the connection is lost.
/// The colour sum is the desktop app's (`shell.rs`), taken at each letter.
export default function ServerTitle({ live }: { live: "live" | "offline" | "connecting" }) {
  const name = window.location.hostname || "Hyrust";
  const root = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    const el = root.current;
    if (!el || live !== "live") return;
    const letters = [...el.querySelectorAll<HTMLSpanElement>("span")];
    const still = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    let frame = 0;
    let last = 0;
    const paint = (now: number) => {
      frame = requestAnimationFrame(paint);
      // about 30 a second, as the desktop app repaints it
      if (now - last < 33) return;
      last = now;
      const time = still ? 0 : now / 1000;
      const dark = document.documentElement.dataset.mode !== "light";
      const left = el.getBoundingClientRect().left;
      for (const s of letters) {
        const r = s.getBoundingClientRect();
        const x = (r.left + r.width / 2 - left) * 0.014;
        const y = r.height * 0.5 * 0.035;
        const bend = 0.9 * Math.sin(x * 0.7 - time * 0.31 + y) + 0.5 * Math.sin(x * 1.9 + time * 0.47 - y * 1.6);
        const hue = (((time * 22 + (x + bend) * 95 + 40 * Math.sin(y * 2 + time * 0.8 + x)) % 360) + 360) % 360;
        s.style.color = dark ? `hsl(${hue} 85% 80%)` : `hsl(${hue} 62% 42%)`;
      }
      if (still) cancelAnimationFrame(frame);
    };
    frame = requestAnimationFrame(paint);
    return () => {
      cancelAnimationFrame(frame);
      for (const s of letters) s.style.color = "";
    };
  }, [live, name]);
  return (
    <h1 ref={root} className={"server-title" + (live === "offline" ? " lost" : "")} title={live === "offline" ? "the connection is lost; reconnecting" : name}>
      {[...name].map((c, i) => (
        <span key={i}>{c}</span>
      ))}
    </h1>
  );
}
