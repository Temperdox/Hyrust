import { useCallback, useEffect, useRef, useState } from "react";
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
          {isImage && <img src={client.contentUrl(file.id)} alt="" draggable={false} />}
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
