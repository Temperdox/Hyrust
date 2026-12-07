import { useCallback, useEffect, useRef, useState } from "react";
import { useClient } from "../api/context";
import { intervalMs, MIN_INTERVAL_MS, setBackdrop, useBackdrop, type BackdropUnit } from "../state/backdrop";
import { useBlurred, useHidden } from "../state/streamMode";
import Segmented from "./Segmented";
import Slider from "./Slider";

/// `loading`: asked for, not yet drawn. `on`: showing. `off`: fading out.
/// `gone`: taken away at once, because stream mode says it must not show.
type Layer = { key: number; id: number; state: "loading" | "on" | "off" | "gone" };

/// How long a faded-out picture stays in the page (longer than the fade).
const FADE_MS = 2200;
const BATCH = 200;

/// Pictures from the archive behind the app, one fading into the next.
/// Stream mode is obeyed: a file it blurs or hides is never shown, and
/// one that is showing when it comes on is taken away at once and
/// another shown, whatever the interval.
export default function Backdrop() {
  const client = useClient();
  const settings = useBackdrop();
  const blurred = useBlurred(client);
  const hidden = useHidden(client);
  const allowed = useCallback((id: number) => !blurred(id) && !hidden(id), [blurred, hidden]);
  const allowedRef = useRef(allowed);
  allowedRef.current = allowed;

  const [layers, setLayers] = useState<Layer[]>([]);
  const layersRef = useRef(layers);
  layersRef.current = layers;
  const pool = useRef<number[]>([]);
  const busy = useRef(false);
  const serial = useRef(0);
  const enabledRef = useRef(settings.enabled);
  enabledRef.current = settings.enabled;

  const current = () => [...layersRef.current].reverse().find((l) => l.state === "on" || l.state === "loading");

  /// Show the next picture stream mode allows: from what is left of the
  /// last random batch, else from a new one. None allowed: show nothing.
  const advance = useCallback(async () => {
    if (busy.current || !enabledRef.current) return;
    busy.current = true;
    try {
      const showing = current()?.id;
      let onlyTheSame = false;
      for (let round = 0; round < 2; round++) {
        while (pool.current.length > 0) {
          const id = pool.current.shift()!;
          if (!allowedRef.current(id)) continue;
          if (id === showing) {
            onlyTheSame = true;
            continue;
          }
          setLayers((ls) => [...ls.filter((l) => l.state !== "loading"), { key: ++serial.current, id, state: "loading" }]);
          return;
        }
        if (round === 1) break;
        const r = await client.search({
          scope: "archive",
          // still pictures only, and none so large it would hold the page up
          terms: ["system:filetype=image", "system:size<30mb"],
          file_domain: null,
          tag_domain: null,
          sort: "random",
          descending: false,
          seed: Date.now(),
          ids_only: true,
          offset: 0,
          limit: BATCH,
        });
        pool.current = r.ids;
      }
      // Nothing else to show: the one picture there is stays, otherwise none.
      if (!onlyTheSame) setLayers((ls) => (ls.some((l) => l.state === "on" || l.state === "loading") ? ls.map((l) => ({ ...l, state: "off" as const })) : ls));
    } catch {
      // the daemon could not be asked: the next turn tries again
    } finally {
      busy.current = false;
    }
  }, [client]);

  // Turned on: a picture now. Turned off: fade to none.
  useEffect(() => {
    if (settings.enabled) {
      void advance();
    } else {
      pool.current = [];
      setLayers((ls) => (ls.length === 0 ? ls : ls.filter((l) => l.state !== "loading").map((l) => ({ ...l, state: "off" as const }))));
    }
  }, [settings.enabled, advance]);

  // The cycle. A tab nobody is looking at does not download pictures.
  const every = intervalMs(settings);
  useEffect(() => {
    if (!settings.enabled) return;
    const t = setInterval(() => {
      if (!document.hidden) void advance();
    }, every);
    return () => clearInterval(t);
  }, [settings.enabled, every, advance]);

  // Stream mode changed (or its lists finished loading). A picture it now
  // forbids goes at once, and another comes without waiting for the cycle.
  useEffect(() => {
    if (!settings.enabled) return;
    const showing = current();
    if (showing && !allowed(showing.id)) {
      setLayers((ls) => ls.filter((l) => l.state !== "loading").map((l) => (allowed(l.id) ? l : { ...l, state: "gone" as const })));
      void advance();
    } else if (!showing) {
      void advance();
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [allowed, settings.enabled]);

  // Faded-out pictures leave the page once their fade is over.
  useEffect(() => {
    if (!layers.some((l) => l.state === "off" || l.state === "gone")) return;
    const t = setTimeout(() => setLayers((ls) => ls.filter((l) => l.state !== "off" && l.state !== "gone")), FADE_MS);
    return () => clearTimeout(t);
  }, [layers]);

  if (layers.length === 0) return null;
  return (
    <div className="backdrop" aria-hidden="true" style={{ "--backdrop-veil": `${100 - settings.strength}%` } as React.CSSProperties}>
      {layers.map((l) => (
        <img
          key={l.key}
          className={l.state}
          src={client.contentUrl(l.id)}
          alt=""
          draggable={false}
          onLoad={() => {
            // Stream mode may have come on while it loaded.
            const ok = allowedRef.current(l.id) && enabledRef.current;
            setLayers((ls) =>
              ls.flatMap((x) => (x.key === l.key ? (ok ? [{ ...x, state: "on" as const }] : []) : [x.state === "on" && ok ? { ...x, state: "off" as const } : x])),
            );
            if (!ok) void advance();
          }}
          onError={() => {
            setLayers((ls) => ls.filter((x) => x.key !== l.key));
            void advance();
          }}
        />
      ))}
    </div>
  );
}

const UNITS: { value: BackdropUnit; label: string }[] = [
  { value: "seconds", label: "seconds" },
  { value: "minutes", label: "minutes" },
  { value: "hours", label: "hours" },
];

/// The settings page's card for it.
export function BackdropCard() {
  const s = useBackdrop();
  const [text, setText] = useState(String(s.every));
  const tooFast = intervalMs(s) === MIN_INTERVAL_MS && s.unit === "seconds" && s.every < MIN_INTERVAL_MS / 1000;
  return (
    <section className="card backdrop-card">
      <div className="card-head">
        <h3>background pictures</h3>
      </div>
      <p className="muted small-note">
        Shows random pictures from your archive behind the app, each fading into the next. Off unless you turn it on, and kept in this browser only. Stream
        mode is obeyed: a picture it blurs or hides is never used, and one that is showing when stream mode comes on is replaced at once.
      </p>
      <label className="inline stream-toggle">
        <input type="checkbox" checked={s.enabled} onChange={(e) => setBackdrop({ enabled: e.target.checked })} />
        <b>show archive pictures as the background</b>
      </label>
      <div className="backdrop-every">
        <span>a new picture every</span>
        <input
          type="number"
          min={1}
          step={1}
          value={text}
          aria-label="how long each picture stays"
          onChange={(e) => {
            setText(e.target.value);
            const n = Number(e.target.value);
            if (Number.isFinite(n) && n > 0) setBackdrop({ every: n });
          }}
          onBlur={() => setText(String(s.every))}
        />
        <Segmented value={s.unit} options={UNITS} onChange={(unit) => setBackdrop({ unit })} label="unit" />
      </div>
      <label className="inline">
        picture strength
        <Slider label="picture strength" min={0} max={100} step={1} value={s.strength} onChange={(v) => setBackdrop({ strength: v })} />
        <span className="muted">{s.strength}%</span>
      </label>
      <p className="muted small-note">Lower fades the pictures into the theme's background (darker in a dark theme, paler in a light one); higher shows more of them.</p>
      {tooFast && <p className="muted small-note">Five seconds is the shortest: each change downloads a whole picture.</p>}
    </section>
  );
}
