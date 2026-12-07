import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { FileSummary } from "../api/bindings/FileSummary";
import { useClient } from "../api/context";
import { useBlurred } from "../state/streamMode";
import { formatSize } from "./tags";

/// Full view of one file over the thumbnail area. The page's left panel stays
/// where it is and follows the current file. Double-click closes, ctrl+wheel
/// zooms around the cursor, drag pans, plain wheel moves between files.
export default function MediaViewer({
  files,
  index,
  onNavigate,
  onClose,
  onArchive,
  onTrash,
  onDetails,
}: {
  files: FileSummary[];
  index: number;
  onNavigate: (index: number) => void;
  onClose: () => void;
  onArchive: () => void;
  onTrash: () => void;
  onDetails: () => void;
}) {
  const client = useClient();
  const blurred = useBlurred(client);
  const file = files[index]!;
  const [scale, setScale] = useState(1);
  const [offset, setOffset] = useState({ x: 0, y: 0 });
  const drag = useRef<{ x: number; y: number; ox: number; oy: number; moved: boolean } | null>(null);
  const stage = useRef<HTMLDivElement>(null);

  // Reset the view when the file changes.
  useEffect(() => {
    setScale(1);
    setOffset({ x: 0, y: 0 });
  }, [file.id]);

  useEffect(() => {
    function onKey(e: KeyboardEvent) {
      const tag = (e.target as HTMLElement)?.tagName;
      if (tag === "INPUT" || tag === "TEXTAREA") return;
      if (e.key === "Escape") onClose();
      else if (e.key === "ArrowRight" || e.key === "PageDown") onNavigate(index + 1);
      else if (e.key === "ArrowLeft" || e.key === "PageUp") onNavigate(index - 1);
      else if (e.key === "Home") onNavigate(0);
      else if (e.key === "End") onNavigate(files.length - 1);
      else if (e.key === "F7") {
        e.preventDefault();
        onArchive();
      } else if (e.key === "Delete") {
        e.preventDefault();
        onTrash();
      } else if (e.key === "0" || e.key === "z") {
        setScale(1);
        setOffset({ x: 0, y: 0 });
      } else if (e.key === "i" || e.key === "F2") {
        e.preventDefault();
        onDetails();
      }
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [index, files.length, onClose, onNavigate, onArchive, onTrash, onDetails]);

  const onWheel = useCallback(
    (e: React.WheelEvent) => {
      if (e.ctrlKey) {
        e.preventDefault();
        const rect = stage.current?.getBoundingClientRect();
        if (!rect) return;
        const factor = Math.exp(-e.deltaY * 0.0015);
        const next = Math.min(32, Math.max(0.1, scale * factor));
        // Zoom around the cursor: keep the point under it fixed.
        const cx = e.clientX - rect.left - rect.width / 2;
        const cy = e.clientY - rect.top - rect.height / 2;
        const k = next / scale;
        setOffset({ x: cx - (cx - offset.x) * k, y: cy - (cy - offset.y) * k });
        setScale(next);
      } else if (!e.shiftKey) {
        e.preventDefault();
        onNavigate(index + (e.deltaY > 0 ? 1 : -1));
      }
    },
    [scale, offset, index, onNavigate],
  );

  // React's wheel listener is passive; attach a native one to allow preventDefault.
  useEffect(() => {
    const el = stage.current;
    if (!el) return;
    const handler = (e: WheelEvent) => {
      if (e.ctrlKey || !e.shiftKey) e.preventDefault();
    };
    el.addEventListener("wheel", handler, { passive: false });
    return () => el.removeEventListener("wheel", handler);
  }, []);

  // The picture after this one, in the direction of travel, is fetched ahead
  // (its smaller copy when it is a big one), so moving on shows it at once.
  const last = useRef(index);
  const ahead = useRef<HTMLImageElement | null>(null);
  useEffect(() => {
    const step = index >= last.current ? 1 : -1;
    last.current = index;
    const next = files[index + step];
    if (!next || !next.mime.startsWith("image/")) return;
    const img = new Image();
    img.src = staged(next) ? client.previewUrl(next.id) : client.contentUrl(next.id);
    ahead.current = img;
    // Dropped if the viewer has moved on before it arrived.
    return () => {
      if (!img.complete) img.src = "";
    };
  }, [index, files, client]);

  const isImage = file.mime.startsWith("image/");
  const isVideo = file.mime.startsWith("video/");
  const isAudio = file.mime.startsWith("audio/");

  return (
    <div className="viewer">
      <div
        className="stage"
        ref={stage}
        onWheel={onWheel}
        onMouseDown={(e) => {
          if (e.button !== 0) return;
          drag.current = { x: e.clientX, y: e.clientY, ox: offset.x, oy: offset.y, moved: false };
        }}
        onMouseMove={(e) => {
          const d = drag.current;
          if (!d) return;
          const dx = e.clientX - d.x;
          const dy = e.clientY - d.y;
          if (Math.abs(dx) + Math.abs(dy) > 2) d.moved = true;
          setOffset({ x: d.ox + dx, y: d.oy + dy });
        }}
        onMouseUp={() => {
          drag.current = null;
        }}
        onMouseLeave={() => {
          drag.current = null;
        }}
        onDoubleClick={onClose}
        onContextMenu={(e) => e.preventDefault()}
      >
        <div
          className={"transform" + (blurred(file.id) ? " stream-blur" : "")}
          style={{ transform: `translate(${offset.x}px, ${offset.y}px) scale(${scale})` }}
        >
          {isImage && staged(file) && (
            <StagedPicture
              key={file.id}
              thumb={file.has_thumbnail ? client.thumbnailUrl(file.id) : null}
              preview={client.previewUrl(file.id)}
              full={client.contentUrl(file.id)}
            />
          )}
          {isImage && !staged(file) && <img src={client.contentUrl(file.id)} alt="" draggable={false} />}
          {isVideo && <video src={client.contentUrl(file.id)} controls autoPlay loop controlsList="nofullscreen" onDoubleClick={(e) => e.preventDefault()} />}
          {isAudio && <audio src={client.contentUrl(file.id)} controls autoPlay />}
          {!isImage && !isVideo && !isAudio && (
            <a className="download" href={client.contentUrl(file.id)} target="_blank" rel="noreferrer">
              open {file.mime_name} ({formatSize(file.size)})
            </a>
          )}
        </div>
      </div>
      <div className="viewer-bar">
        <span>
          {index + 1} / {files.length}
        </span>
        <span>
          {file.mime_name}
          {file.width && file.height ? ` · ${file.width}×${file.height}` : ""} · {formatSize(file.size)} · {file.inbox ? "inbox" : "archived"}
          {scale !== 1 ? ` · ${Math.round(scale * 100)}%` : ""}
        </span>
        <span className="spacer" />
        <span className="muted">double-click closes · ctrl+wheel zooms · drag pans · wheel moves</span>
        <button onClick={onArchive}>{file.inbox ? "archive (F7)" : "to inbox (F7)"}</button>
        <button className="danger" onClick={onTrash}>
          trash (Del)
        </button>
        <button onClick={onClose}>back (Esc)</button>
      </div>
    </div>
  );
}

/// A still picture this big or bigger is shown in steps.
const STAGED_FROM = 768 * 1024;

/// Whether a file is a still picture big enough to be worth showing in steps.
export function staged(f: FileSummary): boolean {
  return f.mime.startsWith("image/") && f.size >= STAGED_FROM && (f.num_frames ?? 0) <= 1 && !f.duration_ms;
}

/// A big picture, shown in steps: its thumbnail at once, a smaller copy as
/// soon as that arrives, and the picture itself when it is ready. The steps
/// lie on top of one another in the same box, so nothing moves between them.
/// The picture itself is asked for once the smaller copy is in, and whatever
/// is still on its way when the viewer moves on is dropped: a browser keeps
/// only a few connections to one server, and pictures nobody is looking at
/// must not hold them.
function StagedPicture({ thumb, preview, full }: { thumb: string | null; preview: string; full: string }) {
  const [got, setGot] = useState<"none" | "preview" | "full">("none");
  const previewEl = useRef<HTMLImageElement>(null);
  const fullEl = useRef<HTMLImageElement>(null);
  useLayoutEffect(() => {
    const els = [previewEl.current, fullEl.current];
    return () => {
      for (const el of els) if (el && !el.complete) el.removeAttribute("src");
    };
  }, []);
  const previewDone = () => setGot((g) => (g === "none" ? "preview" : g));
  return (
    <>
      {got !== "full" && thumb && <img src={thumb} alt="" draggable={false} />}
      {got !== "full" && (
        <img
          ref={previewEl}
          className={got === "none" ? "waiting" : undefined}
          src={preview}
          alt=""
          draggable={false}
          onLoad={previewDone}
          onError={previewDone}
        />
      )}
      <img
        ref={fullEl}
        className={got === "full" ? undefined : "waiting"}
        src={got === "none" ? undefined : full}
        alt=""
        draggable={false}
        onLoad={() => setGot("full")}
      />
    </>
  );
}
