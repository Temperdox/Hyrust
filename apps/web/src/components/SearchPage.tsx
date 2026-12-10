import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useInfiniteQuery, useMutation, useQueryClient } from "@tanstack/react-query";
import type { FileSummary } from "../api/bindings/FileSummary";
import type { SearchRequest } from "../api/bindings/SearchRequest";
import type { Place } from "../api/bindings/Place";
import { useClient } from "../api/context";
import { useHidden } from "../state/streamMode";
import type { Page, QueryState } from "../state/pages";
import SearchPanel from "./SearchPanel";
import TagListPanel from "./TagListPanel";
import PreviewPanel from "./PreviewPanel";
import ThumbnailGrid from "./ThumbnailGrid";
import ConfirmDialog from "./ConfirmDialog";
import ContextMenu, { type MenuSection } from "./ContextMenu";
import ManageTagsDialog from "./ManageTagsDialog";
import { copyText } from "./clipboard";
import FileDetailsDialog from "./FileDetailsDialog";
import MediaViewer from "./MediaViewer";

const PAGE = 256;

type FileAction = "archive" | "inbox" | "trash" | "restore" | "discard" | "purge";

export default function SearchPage({
  page,
  active,
  onQueryChange,
  onPageChange,
  onOpenSearch,
  onStatus,
  onTotal,
  onLibraryChanged,
}: {
  page: Page;
  active: boolean;
  onQueryChange: (q: QueryState) => void;
  onPageChange: (patch: Partial<Page>) => void;
  onOpenSearch: (q: Partial<QueryState>, name?: string) => void;
  onStatus: (s: string) => void;
  onTotal: (total: number) => void;
  onLibraryChanged: () => void;
}) {
  const client = useClient();
  const qc = useQueryClient();
  const q = page.query;
  const [selection, setSelection] = useState<Set<number>>(() => new Set());
  const [anchor, setAnchor] = useState<number | null>(null);
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null);
  const [manageTags, setManageTags] = useState(false);
  /// Clipboard text for the tag manager to offer ("paste tags…"); null when it was opened plainly.
  const [pasteTags, setPasteTags] = useState<string | null>(null);
  const [confirmDiscard, setConfirmDiscard] = useState(false);
  // Permanent deletion asks first; `next` moves the viewer on afterwards.
  const [confirmPurge, setConfirmPurge] = useState<{ ids: number[]; next?: boolean } | null>(null);
  // Files about to go to the trash, after the user says yes; `next` moves
  // the viewer on afterwards.
  const [confirmTrash, setConfirmTrash] = useState<{ ids: number[]; next?: boolean } | null>(null);
  const [details, setDetails] = useState<number | null>(null);
  const [viewer, setViewer] = useState<number | null>(null);

  const request = useMemo<Omit<SearchRequest, "offset" | "limit">>(
    () => ({
      scope: q.scope,
      terms: q.terms,
      file_domain: q.fileDomain,
      tag_domain: q.tagDomain,
      sort: q.sort,
      descending: q.descending,
      seed: q.sort === "random" ? (q.seed ?? Date.now()) : null,
      ids_only: false,
    }),
    [q],
  );

  // A page behind the one shown loads once (its tab shows a count) and then
  // keeps what it has: a change to the library marks it stale, and it reads
  // again when it is looked at, not on every change while out of sight.
  const [loaded, setLoaded] = useState(false);
  const results = useInfiniteQuery({
    queryKey: ["search", request],
    queryFn: ({ pageParam }) => client.search({ ...request, offset: pageParam, limit: PAGE }),
    enabled: active || !loaded,
    initialPageParam: 0,
    getNextPageParam: (last) => {
      const next = last.offset + last.ids.length;
      return next < last.total && last.ids.length > 0 ? next : undefined;
    },
  });

  // Stream mode's hide list: those files are left out of the grid, the
  // viewer's walk and the selection.
  const hidden = useHidden(client);
  const files: FileSummary[] = useMemo(() => (results.data?.pages.flatMap((p) => p.files) ?? []).filter((f) => !hidden(f.id)), [results.data, hidden]);
  const total = results.data?.pages[0]?.total ?? 0;
  const gotData = results.data !== undefined;
  useEffect(() => {
    if (gotData) setLoaded(true);
  }, [gotData]);
  const ids = useMemo(() => files.map((f) => f.id), [files]);
  const hasNextPage = results.hasNextPage ?? false;
  const isFetchingNextPage = results.isFetchingNextPage;
  const fetchNextPage = useCallback(() => void results.fetchNextPage(), [results]);
  const isFetching = results.isFetching;
  const error = results.error;

  // Arranging moves files in the library's import-time order: the daemon
  // edits their import times to sit between their new neighbours, so the
  // order holds in every page and in every viewer that reads the library,
  // not just on this screen. It therefore needs the import time sort.
  const canArrange = q.sort === "import_time";
  const arranging = !!page.arrange && canArrange;
  const arrangeMut = useMutation({
    mutationFn: ({ ids, anchor, place }: { ids: number[]; anchor: number; place: Place }) => client.arrange(ids, anchor, place),
    onSuccess: () => void results.refetch(),
  });
  /// The moving files as displayed, converted to the API's newest-first order.
  const newestFirst = useCallback(
    (moving: Set<number>) => {
      const block = ids.filter((id) => moving.has(id));
      return q.descending ? block : block.reverse();
    },
    [ids, q.descending],
  );
  /// Drop `moving` on the displayed `side` of `target`.
  const moveFiles = useCallback(
    (moving: number[], target: number, side: "before" | "after") => {
      const set = new Set(moving);
      if (set.has(target) || set.size === 0) return;
      // "before" in a newest-first list means newer than the target.
      const place: Place = (side === "before") === q.descending ? "newer" : "older";
      arrangeMut.mutate({ ids: newestFirst(set), anchor: target, place });
    },
    [q.descending, newestFirst, arrangeMut],
  );
  /// Move to the very top or bottom of this search, whatever is loaded.
  const moveToEdge = useCallback(
    async (moving: number[], edge: "top" | "bottom") => {
      const set = new Set(moving);
      if (set.size === 0) return;
      const newest = (edge === "top") === q.descending;
      const r = await client.search({ ...request, ids_only: true, sort: "import_time", descending: newest, offset: 0, limit: set.size + 1 });
      const anchor = r.ids.find((id) => !set.has(id));
      if (anchor === undefined) return;
      arrangeMut.mutate({ ids: newestFirst(set), anchor, place: newest ? "newer" : "older" });
    },
    [q.descending, request, client, newestFirst, arrangeMut],
  );
  const setArrange = useCallback((on: boolean) => onPageChange({ arrange: on }), [onPageChange]);

  useEffect(() => onTotal(total), [total, onTotal]);

  // When the list changes, drop selected files that left it (trashed,
  // archived out of the inbox) but keep ones the grid has not loaded:
  // select all covers the whole query, and a refetch must not shrink it
  // back to the loaded pages.
  const prevIds = useRef<Set<number>>(new Set());
  useEffect(() => {
    const now = new Set(ids);
    const gone = [...prevIds.current].filter((id) => !now.has(id));
    prevIds.current = now;
    if (gone.length === 0) return;
    setSelection((sel) => {
      const keep = new Set([...sel].filter((id) => now.has(id) || !gone.includes(id)));
      return keep.size === sel.size ? sel : keep;
    });
  }, [ids]);

  useEffect(() => {
    if (!active) return;
    const sel = selection.size;
    onStatus(
      `${total.toLocaleString()} files${files.length < total ? ` (${files.length.toLocaleString()} loaded)` : ""}` +
        (sel ? ` · ${sel.toLocaleString()} selected` : "") +
        (arranging ? " · arranging: drag thumbnails into order" : "") +
        (arrangeMut.isPending ? " · moving…" : "") +
        (isFetching ? " · loading…" : ""),
    );
  }, [active, total, files.length, selection.size, isFetching, arranging, arrangeMut.isPending, onStatus]);

  const refresh = useCallback(() => {
    void results.refetch();
    void qc.invalidateQueries({ queryKey: ["tags-summary"] });
    onLibraryChanged();
  }, [results, qc, onLibraryChanged]);

  // The selection in display order, then any selected files the grid has
  // not loaded yet (select all takes the whole query, not just the pages
  // on screen), so actions reach every selected file.
  const selectedIds = useMemo(() => {
    const out = ids.filter((id) => selection.has(id));
    if (selection.size > out.length) {
      const seen = new Set(out);
      for (const id of selection) if (!seen.has(id)) out.push(id);
    }
    return out;
  }, [ids, selection]);
  const focusFile = selectedIds.length === 1 ? (files.find((f) => f.id === selectedIds[0]) ?? null) : null;

  const act = useMutation({
    mutationFn: async ({ action, ids }: { action: FileAction; ids: number[] }) => {
      if (!ids.length) return;
      if (action === "archive") await client.archive(ids);
      if (action === "inbox") await client.inbox(ids);
      if (action === "trash") await client.trash(ids);
      if (action === "restore") await client.restore(ids);
      if (action === "discard") await client.discard(ids);
      if (action === "purge") await client.purge(ids);
    },
    onSuccess: refresh,
  });
  const actOnSelection = useCallback((action: FileAction) => act.mutate({ action, ids: selectedIds }), [act, selectedIds]);

  const select = useCallback(
    (id: number, e: { ctrlKey: boolean; shiftKey: boolean; metaKey: boolean }) => {
      setSelection((sel) => {
        const next = new Set(e.ctrlKey || e.metaKey ? sel : []);
        if (e.shiftKey && anchor !== null) {
          const a = ids.indexOf(anchor);
          const b = ids.indexOf(id);
          if (a >= 0 && b >= 0) {
            for (let i = Math.min(a, b); i <= Math.max(a, b); i++) next.add(ids[i]!);
            return next;
          }
        }
        if ((e.ctrlKey || e.metaKey) && sel.has(id)) next.delete(id);
        else next.add(id);
        return next;
      });
      if (!e.shiftKey) setAnchor(id);
    },
    [anchor, ids],
  );

  // Select all means every file the query matches, loaded or not: the
  // loaded ids go in at once, the rest come from an ids-only search.
  const selectAllCancel = useRef<(() => void) | null>(null);
  useEffect(() => {
    return () => {
      selectAllCancel.current?.();
      selectAllCancel.current = null;
    };
  }, [request]);

  const selectAll = useCallback(() => {
    selectAllCancel.current?.();
    setSelection(new Set(ids));
    if (ids.length >= total) return;
    let cancelled = false;
    selectAllCancel.current = () => {
      cancelled = true;
    };
    void (async () => {
      const all: number[] = [];
      const step = 5000;
      for (let offset = 0; offset < total && !cancelled; offset += step) {
        const r = await client.search({ ...request, ids_only: true, offset, limit: step });
        all.push(...r.ids.filter((id) => !hidden(id)));
        if (r.ids.length < step) break;
      }
      if (!cancelled) setSelection(new Set(all));
    })().catch(() => {});
  }, [ids, total, client, request, hidden]);
  const clearSelection = useCallback(() => setSelection(new Set()), []);

  // The viewer follows and drives the selection so the left panel shows the
  // current file's tags and preview.
  const openViewer = useCallback((id: number) => {
    setViewer(id);
    setSelection(new Set([id]));
    setAnchor(id);
  }, []);
  const viewerIndex = viewer === null ? -1 : ids.indexOf(viewer);
  const navigateViewer = useCallback(
    (i: number) => {
      if (i >= 0 && i < files.length) openViewer(files[i]!.id);
      if (i >= files.length - 8 && hasNextPage && !isFetchingNextPage) fetchNextPage();
    },
    [files, openViewer, hasNextPage, isFetchingNextPage, fetchNextPage],
  );

  // After the viewed file goes: the next one; the one before only at the
  // very end (nothing more to load); the viewer closes with nothing left.
  const stepAfterRemoving = useCallback(() => {
    if (viewerIndex < 0) return;
    if (viewerIndex + 1 < files.length || hasNextPage) navigateViewer(viewerIndex + 1);
    else if (viewerIndex > 0) navigateViewer(viewerIndex - 1);
    else setViewer(null);
  }, [viewerIndex, files.length, hasNextPage, navigateViewer]);

  useEffect(() => {
    if (!active) return;
    function onKey(e: KeyboardEvent) {
      const tag = (e.target as HTMLElement)?.tagName;
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return;
      if (details !== null) return;
      if (viewer !== null || manageTags || confirmDiscard || confirmPurge || confirmTrash) return;
      if (e.key === "F7") {
        e.preventDefault();
        actOnSelection("archive");
      } else if (e.key === "Delete") {
        // Delete means delete: to the trash, or from the trash for good.
        e.preventDefault();
        if (!selectedIds.length) return;
        if (q.fileDomain === "trash") setConfirmPurge({ ids: selectedIds });
        else setConfirmTrash({ ids: selectedIds });
      } else if (e.key === "Insert" && q.fileDomain === "trash") {
        e.preventDefault();
        actOnSelection("restore");
      } else if (e.key === "F3") {
        e.preventDefault();
        if (selectedIds.length) setManageTags(true);
      } else if (e.key === "F2") {
        e.preventDefault();
        if (selectedIds.length === 1) setDetails(selectedIds[0]!);
      } else if (e.key === "F5") {
        e.preventDefault();
        refresh();
      } else if (e.ctrlKey && e.key.toLowerCase() === "a") {
        e.preventDefault();
        selectAll();
      } else if (e.key === "Escape") {
        clearSelection();
        setMenu(null);
      } else if (e.key === "Enter" && selectedIds.length) {
        e.preventDefault();
        openViewer(selectedIds[0]!);
      }
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [
    active,
    viewer,
    manageTags,
    confirmDiscard,
    confirmPurge,
    confirmTrash,
    details,
    actOnSelection,
    q.fileDomain,
    selectedIds,
    refresh,
    selectAll,
    clearSelection,
    openViewer,
  ]);

  const n = selectedIds.length;
  const one = files.find((x) => x.id === selectedIds[0]);
  const menuSections: MenuSection[] = [
    {
      title: `${n} file${n === 1 ? "" : "s"} selected`,
      items: [
        { label: "open in full view (Enter)", action: () => openViewer(selectedIds[0]!), disabled: n === 0 },
        { label: "manage tags… (F3)", action: () => setManageTags(true), disabled: n === 0 },
        { label: "details, ratings, notes and urls… (F2)", action: () => setDetails(selectedIds[0]!), disabled: n !== 1 },
      ],
    },
    {
      title: "inbox",
      items: [
        { label: "archive (F7)", action: () => actOnSelection("archive"), disabled: n === 0 },
        { label: "send back to inbox", action: () => actOnSelection("inbox"), disabled: n === 0 },
      ],
    },
    {
      title: "clipboard and files",
      items: [
        {
          label: "copy sha256",
          action: () => {
            if (one) copyText(one.sha256);
          },
          disabled: n !== 1,
        },
        {
          // every tag of the selection, from every tag service, one per line
          label: "copy tags",
          action: () => {
            void client
              .tagsSummary(selectedIds, null, 5000)
              .then((tags) => copyText([...new Set(tags.map((t) => t.tag))].join("\n")))
              .catch(() => {});
          },
          disabled: n === 0,
        },
        {
          // opens the tag manager with what was copied, to choose the service they go to
          label: "paste tags…",
          action: () => {
            const open = (text: string) => {
              setPasteTags(text);
              setManageTags(true);
            };
            // a browser that will not hand over the clipboard: the dialog takes a ctrl+V instead
            if (navigator.clipboard?.readText) navigator.clipboard.readText().then(open, () => open(""));
            else open("");
          },
          disabled: n === 0,
        },
        { label: "open file in new tab", action: () => one && window.open(client.contentUrl(one.id), "_blank"), disabled: n !== 1 },
      ],
    },
    {
      title: "selection",
      items: [
        { label: "select all (ctrl+A)", action: selectAll },
        { label: "clear selection (Esc)", action: clearSelection },
      ],
    },
    {
      title: "arrange (import time order, stored in the library)",
      items: [
        { label: "move to top", action: () => void moveToEdge(selectedIds, "top"), disabled: n === 0 || !canArrange },
        { label: "move to bottom", action: () => void moveToEdge(selectedIds, "bottom"), disabled: n === 0 || !canArrange },
        {
          label: arranging ? "stop arranging" : "arrange by drag and drop",
          action: () => setArrange(!arranging),
          disabled: !canArrange,
        },
      ],
    },
    {
      title: "delete",
      items: [
        ...(q.fileDomain === "trash"
          ? [
              { label: "delete permanently… (Delete)", action: () => setConfirmPurge({ ids: selectedIds }), disabled: n === 0, danger: true },
              { label: "undelete (Insert)", action: () => actOnSelection("restore"), disabled: n === 0 },
            ]
          : [{ label: "send to trash… (Delete)", action: () => setConfirmTrash({ ids: selectedIds }), disabled: n === 0, danger: true }]),
        { label: "remove as if never imported…", action: () => setConfirmDiscard(true), disabled: n === 0, danger: true },
      ],
    },
  ];

  return (
    <div className="search-page">
      <aside className="sidebar">
        <SearchPanel
          query={q}
          onChange={onQueryChange}
          onOpenInNewPage={(nq) => onOpenSearch(nq)}
          arrange={arranging}
          canArrange={canArrange}
          onArrange={setArrange}
        />
        <TagListPanel
          ids={selectedIds.length ? selectedIds : ids.slice(0, 1024)}
          scope={selectedIds.length ? `${selectedIds.length.toLocaleString()} selected` : "page"}
          tagDomain={q.tagDomain}
          onInclude={(t) => onQueryChange({ ...q, terms: q.terms.includes(t) ? q.terms : [...q.terms, t] })}
          onExclude={(t) => onQueryChange({ ...q, terms: q.terms.includes("-" + t) ? q.terms : [...q.terms, "-" + t] })}
          onOpenInNewPage={(t) => onOpenSearch({ ...q, terms: [t] }, t)}
          onSearchOnly={(t) => onQueryChange({ ...q, terms: [t] })}
        />
        <PreviewPanel file={focusFile} onOpen={openViewer} />
      </aside>
      <div className="content">
        {error && <p className="error">search failed: {(error as Error).message}</p>}
        <ThumbnailGrid
          files={files}
          selection={selection}
          reveal={viewer}
          hasMore={hasNextPage}
          loadMore={() => {
            if (!isFetchingNextPage) fetchNextPage();
          }}
          arrange={arranging}
          onMove={moveFiles}
          onSelect={select}
          onOpen={openViewer}
          onContextMenu={(id, e) => {
            if (!selection.has(id)) {
              setSelection(new Set([id]));
              setAnchor(id);
            }
            setMenu({ x: e.clientX, y: e.clientY });
          }}
          onBackgroundClick={clearSelection}
        />
        {viewer !== null && viewerIndex >= 0 && (
          <MediaViewer
            files={files}
            index={viewerIndex}
            onNavigate={navigateViewer}
            onClose={() => setViewer(null)}
            onArchive={() => {
              const f = files[viewerIndex]!;
              act.mutate({ action: f.inbox ? "archive" : "inbox", ids: [f.id] });
            }}
            onDetails={() => setDetails(files[viewerIndex]!.id)}
            onTrash={() => {
              const f = files[viewerIndex]!;
              if (q.fileDomain === "trash") setConfirmPurge({ ids: [f.id], next: true });
              else setConfirmTrash({ ids: [f.id], next: true });
            }}
          />
        )}
      </div>
      {menu && <ContextMenu x={menu.x} y={menu.y} sections={menuSections} onClose={() => setMenu(null)} />}
      {confirmDiscard && (
        <ConfirmDialog
          title={`remove ${n} file${n === 1 ? "" : "s"} as if never imported?`}
          body="Deletes the files from disk from any domain and keeps no deletion record, so the same files would be imported again as new. Use this to clean up after a test; for normal deletion send files to the trash."
          confirmLabel="remove and forget"
          pending={act.isPending}
          onConfirm={() => {
            setConfirmDiscard(false);
            actOnSelection("discard");
          }}
          onCancel={() => setConfirmDiscard(false)}
        />
      )}
      {confirmTrash && (
        <ConfirmDialog
          title={`send ${confirmTrash.ids.length} file${confirmTrash.ids.length === 1 ? "" : "s"} to the trash?`}
          body="They stay in the trash until you delete them permanently, so this can be undone."
          confirmLabel="yes"
          cancelLabel="no"
          focus="confirm"
          pending={act.isPending}
          onConfirm={() => {
            const { ids, next } = confirmTrash;
            setConfirmTrash(null);
            act.mutate({ action: "trash", ids });
            if (next) stepAfterRemoving();
          }}
          onCancel={() => setConfirmTrash(null)}
        />
      )}
      {confirmPurge && (
        <ConfirmDialog
          title={`delete ${confirmPurge.ids.length} file${confirmPurge.ids.length === 1 ? "" : "s"} permanently?`}
          body="Deletes the files from disk and keeps a deletion record, so the same files are not imported again by accident. This cannot be undone."
          confirmLabel="delete permanently"
          focus="confirm"
          pending={act.isPending}
          onConfirm={() => {
            const { ids, next } = confirmPurge;
            setConfirmPurge(null);
            act.mutate({ action: "purge", ids });
            if (next) stepAfterRemoving();
          }}
          onCancel={() => setConfirmPurge(null)}
        />
      )}
      {details !== null && <FileDetailsDialog id={details} onClose={() => setDetails(null)} />}
      {manageTags && selectedIds.length > 0 && <ManageTagsDialog
          ids={selectedIds}
          paste={pasteTags}
          onClose={() => {
            setManageTags(false);
            setPasteTags(null);
          }}
          onChanged={refresh}
        />}
    </div>
  );
}
