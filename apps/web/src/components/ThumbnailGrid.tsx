import { useCallback, useEffect, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import type { FileSummary } from "../api/bindings/FileSummary";
import { useClient } from "../api/context";
import { useBlurred } from "../state/streamMode";
import { useThumbCache } from "../api/thumbs";
import { AnimationIcon, GripIcon, InboxIcon, SoundIcon, VideoIcon } from "./Icons";
import { formatDuration, formatSize } from "./tags";

/// Cells are at least this wide; they stretch so a row always fills the grid.
const MIN_CELL = 200;
const GAP = 8;
/// Rows beyond the viewport whose thumbnails are fetched before they scroll in.
const PREFETCH_ROWS = 24;

export type DropSide = "before" | "after";

export default function ThumbnailGrid({
  files,
  selection,
  reveal = null,
  hasMore,
  loadMore,
  onSelect,
  onOpen,
  onContextMenu,
  onBackgroundClick,
  arrange = false,
  onMove,
}: {
  files: FileSummary[];
  selection: Set<number>;
  /// A file to keep in view (the one the viewer shows).
  reveal?: number | null;
  hasMore: boolean;
  loadMore: () => void;
  onSelect: (id: number, e: { ctrlKey: boolean; shiftKey: boolean; metaKey: boolean }) => void;
  onOpen: (id: number) => void;
  onContextMenu: (id: number, e: { clientX: number; clientY: number }) => void;
  onBackgroundClick: () => void;
  /** Thumbnails can be dragged to new positions. */
  arrange?: boolean;
  /** Put `ids` before or after the file `target`, keeping their relative order. */
  onMove?: (ids: number[], target: number, side: DropSide) => void;
}) {
  const client = useClient();
  // Drag and drop reordering. The set being moved is fixed at drag start so
  // selection changes during the drag cannot change what lands.
  const moving = useRef<number[]>([]);
  const [dragging, setDragging] = useState<Set<number>>(() => new Set());
  const [drop, setDrop] = useState<{ id: number; side: DropSide } | null>(null);
  const dragStart = useCallback(
    (id: number, e: React.DragEvent) => {
      const ids = selection.has(id) ? files.filter((f) => selection.has(f.id)).map((f) => f.id) : [id];
      if (!selection.has(id)) onSelect(id, { ctrlKey: false, shiftKey: false, metaKey: false });
      moving.current = ids;
      setDragging(new Set(ids));
      e.dataTransfer.effectAllowed = "move";
      e.dataTransfer.setData("text/plain", ids.join(","));
    },
    [files, selection, onSelect],
  );
  const dragOverCell = useCallback((id: number, e: React.DragEvent) => {
    e.preventDefault();
    e.dataTransfer.dropEffect = "move";
    const r = e.currentTarget.getBoundingClientRect();
    const side: DropSide = e.clientX < r.left + r.width / 2 ? "before" : "after";
    setDrop((d) => (d && d.id === id && d.side === side ? d : { id, side }));
  }, []);
  const dropOnCell = useCallback(
    (id: number, e: React.DragEvent) => {
      e.preventDefault();
      const r = e.currentTarget.getBoundingClientRect();
      const side: DropSide = e.clientX < r.left + r.width / 2 ? "before" : "after";
      if (moving.current.length && !moving.current.includes(id)) onMove?.(moving.current, id, side);
      moving.current = [];
      setDragging(new Set());
      setDrop(null);
    },
    [onMove],
  );
  const dragEnd = useCallback(() => {
    moving.current = [];
    setDragging(new Set());
    setDrop(null);
  }, []);
  const [thumbs, thumbVersion] = useThumbCache(client);
  const blurred = useBlurred(client);
  const scrollRef = useRef<HTMLDivElement>(null);
  const [layout, setLayout] = useState({ columns: 5, cell: MIN_CELL });
  const lastTop = useRef(0);
  const direction = useRef<1 | -1>(1);

  useEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const update = () => {
      const width = el.clientWidth;
      const columns = Math.max(1, Math.floor((width - GAP) / (MIN_CELL + GAP)));
      const cell = Math.floor((width - GAP * (columns + 1)) / columns);
      setLayout((l) => (l.columns === columns && l.cell === cell ? l : { columns, cell }));
    };
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const { columns, cell } = layout;
  const rows = Math.ceil(files.length / columns);
  const virtualizer = useVirtualizer({
    count: rows,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => cell + GAP,
    overscan: 6,
  });
  useEffect(() => virtualizer.measure(), [cell, virtualizer]);

  // Keep the file the viewer is on in view, so stepping through files with
  // the arrow keys and closing the viewer lands the grid on the same file
  // rather than wherever it was scrolled before.
  useEffect(() => {
    if (reveal == null) return;
    const i = files.findIndex((f) => f.id === reveal);
    if (i < 0) return;
    virtualizer.scrollToIndex(Math.floor(i / columns), { align: "auto" });
  }, [reveal, files, columns, virtualizer]);

  const items = virtualizer.getVirtualItems();
  const firstRow = items[0]?.index ?? 0;
  const lastRow = items[items.length - 1]?.index ?? -1;
  useEffect(() => {
    if (hasMore && lastRow >= rows - PREFETCH_ROWS / 2) loadMore();
  }, [lastRow, rows, hasMore, loadMore]);

  // Ask the thumbnail cache for what is on screen first, then for the rows
  // ahead in the scroll direction, then behind, so a fast fling finds the
  // bytes already in memory and only has to decode them.
  useEffect(() => {
    if (lastRow < 0) return;
    const ids: number[] = [];
    const push = (from: number, to: number) => {
      for (let r = Math.max(0, from); r <= Math.min(rows - 1, to); r++) {
        for (let c = 0; c < columns; c++) {
          const f = files[r * columns + c];
          if (f?.has_thumbnail) ids.push(f.id);
        }
      }
    };
    push(firstRow, lastRow);
    if (direction.current === 1) {
      push(lastRow + 1, lastRow + PREFETCH_ROWS);
      push(firstRow - PREFETCH_ROWS / 2, firstRow - 1);
    } else {
      push(firstRow - PREFETCH_ROWS, firstRow - 1);
      push(lastRow + 1, lastRow + PREFETCH_ROWS / 2);
    }
    thumbs.retainQueued(new Set(ids));
    thumbs.want(ids);
    // `thumbVersion` ticks on every arrival or failure, so a cell whose
    // request was dropped or failed is asked for again while on screen.
  }, [firstRow, lastRow, rows, columns, files, thumbs, thumbVersion]);

  return (
    <div
      className={"grid" + (arrange ? " arrange" : "")}
      ref={scrollRef}
      onDragOver={
        arrange
          ? (e) => {
              // Allow drops anywhere in the grid and scroll when the pointer
              // nears an edge so long pages can be rearranged end to end.
              e.preventDefault();
              const el = e.currentTarget;
              const r = el.getBoundingClientRect();
              if (e.clientY < r.top + 70) el.scrollTop -= 14;
              else if (e.clientY > r.bottom - 70) el.scrollTop += 14;
            }
          : undefined
      }
      onDrop={
        arrange
          ? (e) => {
              e.preventDefault();
              dragEnd();
            }
          : undefined
      }
      onScroll={(e) => {
        const top = e.currentTarget.scrollTop;
        if (top !== lastTop.current) direction.current = top > lastTop.current ? 1 : -1;
        lastTop.current = top;
      }}
      onMouseDown={(e) => {
        const t = e.target as HTMLElement;
        if (t === e.currentTarget || t.classList.contains("rows") || t.classList.contains("row")) onBackgroundClick();
      }}
    >
      <div className="rows" style={{ height: virtualizer.getTotalSize(), position: "relative" }}>
        {items.map((row) => (
          <div
            key={row.key}
            className="row"
            style={{
              position: "absolute",
              top: 0,
              left: 0,
              width: "100%",
              transform: `translateY(${row.start}px)`,
              gridTemplateColumns: `repeat(${columns}, ${cell}px)`,
              gap: GAP,
              padding: `0 ${GAP}px`,
            }}
          >
            {files.slice(row.index * columns, row.index * columns + columns).map((f) => (
              <Cell
                key={f.id}
                file={f}
                size={cell}
                blurred={blurred(f.id)}
                selected={selection.has(f.id)}
                src={!f.has_thumbnail || thumbs.isMissing(f.id) ? null : (thumbs.get(f.id) ?? (thumbs.direct ? client.thumbnailUrl(f.id) : undefined))}
                onSelect={onSelect}
                onOpen={onOpen}
                onContextMenu={onContextMenu}
                arrange={arrange}
                dragging={dragging.has(f.id)}
                dropSide={drop?.id === f.id ? drop.side : null}
                onDragStart={dragStart}
                onDragOver={dragOverCell}
                onDrop={dropOnCell}
                onDragEnd={dragEnd}
              />
            ))}
          </div>
        ))}
      </div>
      {arrange && files.length > 0 && (
        <div className="arrange-hint" role="status">
          <GripIcon /> arranging: drag thumbnails to reorder, selected files move together
        </div>
      )}
      {files.length === 0 && <p className="empty">no files match</p>}
    </div>
  );
}

function Cell({
  file: f,
  size,
  blurred,
  selected,
  src,
  onSelect,
  onOpen,
  onContextMenu,
  arrange,
  dragging,
  dropSide,
  onDragStart,
  onDragOver,
  onDrop,
  onDragEnd,
}: {
  file: FileSummary;
  size: number;
  /** Stream mode hides this picture. */
  blurred: boolean;
  selected: boolean;
  /** null: no thumbnail exists; undefined: still on its way. */
  src: string | null | undefined;
  onSelect: (id: number, e: { ctrlKey: boolean; shiftKey: boolean; metaKey: boolean }) => void;
  onOpen: (id: number) => void;
  onContextMenu: (id: number, e: { clientX: number; clientY: number }) => void;
  arrange: boolean;
  dragging: boolean;
  dropSide: DropSide | null;
  onDragStart: (id: number, e: React.DragEvent) => void;
  onDragOver: (id: number, e: React.DragEvent) => void;
  onDrop: (id: number, e: React.DragEvent) => void;
  onDragEnd: () => void;
}) {
  const [broken, setBroken] = useState(false);
  useEffect(() => {
    setBroken(false);
  }, [src]);
  const isVideo = f.mime.startsWith("video/");
  const isAnimation = f.mime_name.startsWith("animated") || f.mime === "image/apng";
  const hasIcons = isVideo || isAnimation || !!f.has_audio || f.inbox || f.duration_ms != null;
  return (
    <div
      className={
        "cell" +
        (blurred ? " stream-blur" : "") +
        (selected ? " selected" : "") +
        (f.inbox ? " inbox" : "") +
        (dragging ? " dragging" : "") +
        (dropSide ? ` drop-${dropSide}` : "")
      }
      style={{ width: size, height: size }}
      data-id={f.id}
      draggable={arrange}
      onDragStart={arrange ? (e) => onDragStart(f.id, e) : undefined}
      onDragOver={arrange ? (e) => onDragOver(f.id, e) : undefined}
      onDrop={arrange ? (e) => onDrop(f.id, e) : undefined}
      onDragEnd={arrange ? onDragEnd : undefined}
      onMouseDown={(e) => {
        // In arrange mode a press on an already selected cell must not
        // collapse the selection, or a group drag would move one file.
        if (e.button === 0 && !(arrange && selected && !e.ctrlKey && !e.shiftKey && !e.metaKey)) onSelect(f.id, e);
      }}
      onClick={(e) => {
        if (arrange && selected && !e.ctrlKey && !e.shiftKey && !e.metaKey && e.detail === 1) onSelect(f.id, e);
      }}
      onDoubleClick={() => onOpen(f.id)}
      onContextMenu={(e) => {
        e.preventDefault();
        onContextMenu(f.id, e);
      }}
      title={`${f.mime_name} · ${f.width ?? "?"}×${f.height ?? "?"} · ${formatSize(f.size)}${f.creators.length ? "\n" + f.creators.join(", ") : ""}`}
    >
      {src && !broken ? (
        <img src={src} decoding="async" alt="" draggable={false} onError={() => setBroken(true)} />
      ) : src === undefined && !broken ? (
        <span className="loading-thumb" aria-hidden="true" />
      ) : (
        <span className="noimage">{f.mime_name}</span>
      )}
      {(f.creators.length > 0 || hasIcons) && (
        <div className="banner">
          <span className="banner-text">{f.creators.join(", ")}</span>
          <span className="banner-icons">
            {f.duration_ms != null && <span className="duration">{formatDuration(f.duration_ms)}</span>}
            {isVideo && <VideoIcon />}
            {isAnimation && <AnimationIcon />}
            {f.has_audio && <SoundIcon />}
            {f.inbox && <InboxIcon />}
          </span>
        </div>
      )}
    </div>
  );
}
