import { useEffect, useMemo, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { Game } from "../api/bindings/Game";
import type { GameBody } from "../api/bindings/GameBody";
import type { GameCard } from "../api/bindings/GameCard";
import type { GameFolder } from "../api/bindings/GameFolder";
import type { GameSort } from "../api/bindings/GameSort";
import type { NexusSettings } from "../api/bindings/NexusSettings";
import type { NexusTask } from "../api/bindings/NexusTask";
import { useClient } from "../api/context";
import { tagStyle } from "../state/tagColor";
import ConfirmDialog from "./ConfirmDialog";
import { FolderPicker } from "./LibrarySetup";
import { DownloadIcon, EditIcon, ExternalIcon, HeartIcon, StarIcon } from "./Icons";
import Segmented from "./Segmented";
import Select from "./Select";
import TagListInput from "./TagListInput";

/// Nexus, the game library: the grid of covers with its search, and a
/// game's page (`nexus.rs` in the desktop app is the same page).

const SORTS: { label: string; sort: GameSort; descending: boolean }[] = [
  { label: "Title", sort: "title", descending: false },
  { label: "Recently added", sort: "added", descending: true },
  { label: "Recently updated", sort: "updated", descending: true },
  { label: "Last played", sort: "last_played", descending: true },
  { label: "Most played", sort: "play_time", descending: true },
  { label: "Highest rated", sort: "rating", descending: true },
  { label: "Collection order", sort: "collection", descending: false },
];
const PROGRESS = ["not-started", "in-progress", "finished", "on-hold", "dropped"];
const PROGRESS_SAID = ["Not started", "Playing", "Finished", "On hold", "Dropped"];
const CATEGORIES = ["game", "comic", "animation", "asset", "mod"];
const CATEGORIES_SAID = ["Game", "Comic", "Animation", "Asset", "Mod"];
type Filter = "all" | "favourites" | "updates";

function hours(s: number) {
  if (s === 0) return "Never played";
  if (s < 3600) return `${Math.ceil(s / 60)} min`;
  return `${(s / 3600).toFixed(1)} h`;
}

/** The site offers a newer version than yours (as the server's `newer`). */
function hasUpdate(g: Game) {
  if (g.version.trim() === "" || g.your_version.trim() === "") return false;
  const nums = (v: string) => (v.match(/\d+/g) ?? []).map(Number);
  const [x, y] = [nums(g.version), nums(g.your_version)];
  if (x.length === 0 || y.length === 0) {
    const n = (v: string) => v.trim().replace(/^[vV]/, "").toLowerCase();
    return n(g.version) !== n(g.your_version);
  }
  for (let i = 0; i < Math.max(x.length, y.length); i++) {
    if (i >= x.length) return false;
    if (i >= y.length) return true;
    if (x[i] !== y[i]) return x[i]! > y[i]!;
  }
  return false;
}

export default function GamesPage({ active, onStatus }: { active: boolean; onStatus: (s: string) => void }) {
  const [open, setOpen] = useState<number | null>(null);
  const [view, setView] = useState<"library" | "downloads" | "settings">("library");
  if (open !== null) return <GameView id={open} active={active} onStatus={onStatus} onBack={() => setOpen(null)} />;
  if (view === "downloads") return <Downloads active={active} onStatus={onStatus} onBack={() => setView("library")} />;
  if (view === "settings") return <Settings active={active} onStatus={onStatus} onBack={() => setView("library")} />;
  return <Library active={active} onStatus={onStatus} onOpen={setOpen} onDownloads={() => setView("downloads")} onSettings={() => setView("settings")} />;
}

/** Bytes, said short. */
function size(b: number) {
  if (b >= 2 ** 30) return `${(b / 2 ** 30).toFixed(1)} GB`;
  if (b >= 2 ** 20) return `${(b / 2 ** 20).toFixed(1)} MB`;
  if (b >= 2 ** 10) return `${Math.round(b / 2 ** 10)} KB`;
  return `${b} B`;
}

const openTab = (url: string) => window.open(url, "_blank", "noopener,noreferrer");

const day = (ms: number) => new Date(ms).toISOString().slice(0, 10);

/** The server's queue: read every 2 s while something runs, else every 15 s. */
function useTasks(active: boolean) {
  const client = useClient();
  return useQuery({
    queryKey: ["nexus-tasks"],
    queryFn: () => client.nexusTasks(),
    refetchInterval: (q) => (!active ? false : q.state.data?.tasks.some((t) => t.state === "running" || t.state === "queued") ? 2000 : 15000),
  });
}

const live = (t: NexusTask) => t.state === "running" || t.state === "queued" || t.state === "waiting" || t.state === "paused";

function Library({
  active,
  onStatus,
  onOpen,
  onDownloads,
  onSettings,
}: {
  active: boolean;
  onStatus: (s: string) => void;
  onOpen: (id: number) => void;
  onDownloads: () => void;
  onSettings: () => void;
}) {
  const tasks = useTasks(active);
  const running = tasks.data?.tasks.filter((t) => t.state === "running" || t.state === "queued").length ?? 0;
  const client = useClient();
  const qc = useQueryClient();
  const [text, setText] = useState("");
  const [terms, setTerms] = useState<string[]>([]);
  const [filter, setFilter] = useState<Filter>("all");
  // newest first, as the file pages show imports: a game just added is at the top
  const [sortAt, setSortAt] = useState(1);
  const [typed, setTyped] = useState("");
  const [adding, setAdding] = useState<string | null>(null);
  useEffect(() => {
    const t = setTimeout(() => setTyped(text.trim()), 300);
    return () => clearTimeout(t);
  }, [text]);
  const { sort, descending } = SORTS[sortAt]!;
  const search = { text: typed, terms, sort, descending, favourites: filter === "favourites", updates: filter === "updates", offset: 0, limit: 2000 };
  const list = useQuery({ queryKey: ["games", search], queryFn: () => client.games(search), placeholderData: (p) => p });
  useEffect(() => {
    if (active && list.data) onStatus(`${list.data.total.toLocaleString()} ${list.data.total === 1 ? "game" : "games"}`);
  }, [active, list.data, onStatus]);
  const [manual, setManual] = useState<string | null>(null);
  const add = useMutation({
    mutationFn: (url: string) => client.addGameFromUrl(url),
    onSuccess: (r) => {
      setAdding(null);
      qc.invalidateQueries({ queryKey: ["games"] });
      qc.invalidateQueries({ queryKey: ["nexus-tasks"] });
      onOpen(r.game.id);
    },
  });
  const searching = typed !== "" || terms.length > 0 || filter !== "all";
  return (
    <div className="games-page">
      <div className="games-head">
        <input className="games-text" value={text} onChange={(e) => setText(e.target.value)} placeholder="Search title or developer" />
        <div className="games-terms">
          <TagListInput games value={terms} onChange={setTerms} placeholder="Filter tags (e.g. engine:renpy -collection:later)" />
        </div>
        <Segmented<Filter>
          value={filter}
          onChange={setFilter}
          options={[
            { value: "all", label: "All" },
            { value: "favourites", label: "Favorites" },
            { value: "updates", label: "Updates" },
          ]}
        />
        <Select value={String(sortAt)} onChange={(e) => setSortAt(Number(e.target.value))}>
          {SORTS.map((s, i) => (
            <option key={s.label} value={i}>
              {s.label}
            </option>
          ))}
        </Select>
        <button className="primary" onClick={() => setAdding("")}>
          Add game
        </button>
        <button onClick={onDownloads} className="game-dl-btn" title="Update checks and downloads">
          <DownloadIcon size={15} />
          <span>Downloads{running > 0 ? ` (${running})` : ""}</span>
        </button>
        <button onClick={onSettings} title="Where games, archives and pictures are kept">
          Settings
        </button>
      </div>
      {list.error && <p className="error">{String((list.error as Error).message)}</p>}
      {!list.data ? (
        <p className="muted">Loading games…</p>
      ) : list.data.games.length === 0 ? (
        searching ? (
          <p className="muted">No matching games</p>
        ) : (
          <div className="card games-empty">
            <h3>No games yet</h3>
            <p className="muted small-note">
              Click “Add game” to add one from its page or by hand.
            </p>
          </div>
        )
      ) : (
        <div className="games-grid">
          {list.data.games.map((g) => (
            <Card key={g.id} g={g} onOpen={() => onOpen(g.id)} />
          ))}
        </div>
      )}
      {adding !== null && (
        <div className="modal" role="presentation" onMouseDown={(e) => e.target === e.currentTarget && setAdding(null)}>
          <form
            className="dialog confirm-dialog add-game"
            onSubmit={(e) => {
              e.preventDefault();
              if (looksLikePage(adding) && !add.isPending) add.mutate(adding.trim());
            }}
          >
            <div className="dialog-head">
              <strong>Add a game</strong>
            </div>
            <label className="games-label">
              The game's page
              <input autoFocus value={adding} onChange={(e) => setAdding(e.target.value)} placeholder="https://f95zone.to/threads/…" />
            </label>
            <p className="muted small-note">
              F95zone, DLsite, itch.io, TFGamesSite or any other page. The server reads it, through your network routes, for the title, cover, screenshots, tags and downloads.
            </p>
            {add.error && <p className="error">{String((add.error as Error).message)}</p>}
            <div className="dialog-actions">
              <button
                type="button"
                disabled={add.isPending}
                onClick={() => {
                  setManual(adding);
                  setAdding(null);
                }}
              >
                Add manually…
              </button>
              <span className="spacer" />
              <button type="button" onClick={() => setAdding(null)}>
                Cancel
              </button>
              <button className="primary" type="submit" disabled={!looksLikePage(adding) || add.isPending}>
                {add.isPending ? "Adding…" : "Add"}
              </button>
            </div>
          </form>
        </div>
      )}
      {manual !== null && (
        <ManualAdd
          source={manual}
          onBack={() => {
            setAdding(lines(manual)[0] ?? "");
            setManual(null);
          }}
          onClose={() => setManual(null)}
          onAdded={(g) => {
            setManual(null);
            qc.invalidateQueries({ queryKey: ["games"] });
            onOpen(g.id);
          }}
        />
      )}
    </div>
  );
}

function prettyEngine(raw: string) {
  switch (raw.trim().toLowerCase()) {
    case "renpy":
    case "ren'py":
      return "Ren'Py";
    case "rpgm":
    case "rpgmaker":
    case "rpg maker":
      return "RPGM";
    case "unity":
      return "Unity";
    case "unreal":
    case "ue4":
    case "ue5":
      return "Unreal";
    case "html":
    case "twine":
    case "web":
      return "HTML";
    case "wolf":
    case "wolf rpg":
      return "Wolf";
    case "godot":
      return "Godot";
    default:
      return raw.trim();
  }
}

function shortHours(s: number) {
  if (s === 0) return "";
  if (s < 3600) return `${Math.ceil(s / 60)}m`;
  return `${(s / 3600).toFixed(1)}h`;
}

function siteClass(site: string) {
  const s = site.toLowerCase();
  if (s.includes("itch")) return "site-itch";
  if (s.includes("dlsite")) return "site-dlsite";
  if (s.includes("f95")) return "site-f95";
  if (s.includes("tfgames")) return "site-tfgames";
  return "";
}

function Card({ g, onOpen }: { g: GameCard; onOpen: () => void }) {
  const client = useClient();
  const qc = useQueryClient();
  const [failed, setFailed] = useState(false);
  const toggleFav = useMutation({
    mutationFn: () => client.editGame(g.id, { favourite: !g.favourite } as GameBody),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["games"] }),
  });
  const ver = g.your_version && g.update && g.version ? `${g.your_version} → ${g.version}` : g.your_version || g.version;
  const played = shortHours(g.play_seconds);
  const line = [g.developer, ver, played].filter(Boolean).join(" · ");
  const eng = g.engine ? prettyEngine(g.engine) : "";
  const hasBottom = Boolean(eng || g.rating > 0 || g.installed);
  return (
    <div className={"game-card" + (g.favourite ? " is-fav" : "")}>
      <div className="game-cover-wrap">
        <button type="button" className="game-cover-hit" onClick={onOpen} title={g.title}>
          <div className="game-cover">
            {g.cover && !failed ? (
              <img src={client.gameImageUrl(g.cover)} alt="" loading="lazy" onError={() => setFailed(true)} />
            ) : (
              <span className="game-cover-title">{g.title}</span>
            )}
            {hasBottom && <div className="game-cover-scrim" aria-hidden="true" />}
            {g.update && <span className="game-update">UPDATE</span>}
            {hasBottom && (
              <div className="game-cover-foot">
                <div className="game-cover-pills">
                  {g.installed && (
                    <span className="game-pill ready">
                      <span className="game-ready-dot" />
                      ready
                    </span>
                  )}
                  {eng && <span className="game-pill">{eng}</span>}
                </div>
                {g.rating > 0 && (
                  <span className="game-pill rating">
                    <StarIcon size={11} />
                    {g.rating.toFixed(1)}
                  </span>
                )}
              </div>
            )}
          </div>
        </button>
        <button
          type="button"
          className={"game-fav" + (g.favourite ? " on" : "")}
          aria-label={g.favourite ? "remove from favourites" : "add to favourites"}
          title={g.favourite ? "remove from favourites" : "add to favourites"}
          onClick={(e) => {
            e.stopPropagation();
            toggleFav.mutate();
          }}
        >
          <HeartIcon size={13} filled={g.favourite} />
        </button>
      </div>
      <button type="button" className="game-caption" onClick={onOpen} title={g.title}>
        <span className="game-title">{g.title}</span>
        {line && <span className="game-line muted">{line}</span>}
      </button>
    </div>
  );
}

/** The fields of a game's page as typed. */
type Draft = {
  title: string;
  developers: string;
  description: string;
  engine: string;
  category: string;
  progress: string;
  tags: string[];
  rating: number;
  favourite: boolean;
  disliked: boolean;
  version: string;
  your_version: string;
  sources: string;
  links: string;
  launch: string;
  notes: string;
};

const draftOf = (g: Game): Draft => ({
  title: g.title,
  developers: g.developers.join(", "),
  description: g.description,
  engine: g.engine,
  category: g.category || "game",
  progress: g.progress || "not-started",
  tags: g.tags,
  rating: g.rating,
  favourite: g.favourite,
  disliked: g.disliked,
  version: g.version,
  your_version: g.your_version,
  sources: g.sources.map((s) => s.url).join("\n"),
  links: g.links.join("\n"),
  launch: g.launch,
  notes: g.notes,
});

const lines = (t: string) =>
  t
    .split("\n")
    .map((l) => l.trim())
    .filter(Boolean);

/** What changed, as the body to send. */
function bodyOf(was: Draft, now: Draft): GameBody {
  const b: Partial<GameBody> = {};
  const text = ["title", "description", "engine", "version", "your_version", "launch", "notes"] as const;
  for (const k of text) if (was[k] !== now[k]) b[k] = now[k].trim();
  if (was.developers !== now.developers)
    b.developers = now.developers
      .split(",")
      .map((d) => d.trim())
      .filter(Boolean);
  if (was.category !== now.category) b.category = now.category;
  if (was.progress !== now.progress) b.progress = now.progress;
  if (was.tags.join("\n") !== now.tags.join("\n")) b.tags = now.tags;
  if (was.rating !== now.rating) b.rating = now.rating;
  if (was.favourite !== now.favourite) b.favourite = now.favourite;
  if (was.disliked !== now.disliked) b.disliked = now.disliked;
  if (was.sources !== now.sources) b.sources = lines(now.sources).map((url) => ({ url, site: "", id: "", checked_ms: null }));
  if (was.links !== now.links) b.links = lines(now.links);
  return b as GameBody;
}

const looksLikePage = (u: string) => /^https?:\/\/\S{4,}$/.test(u.trim());

/** A picture for a game added by hand: a file from this computer, or a web address the server fetches. */
type NewPicture = { file: File; preview: string } | { url: string };

/** One picture place of the add-by-hand form: drop, click to choose, or a web address. */
function PicturePlace({ what, label, pictures, onChange, busy }: { what: "cover" | "banner" | "screenshot"; label: string; pictures: NewPicture[]; onChange: (p: NewPicture[]) => void; busy: boolean }) {
  const [over, setOver] = useState(false);
  const [url, setUrl] = useState("");
  const input = useRef<HTMLInputElement>(null);
  const many = what === "screenshot";
  const take = (files: FileList | null) => {
    const got = [...(files ?? [])].filter((f) => f.type.startsWith("image/") || /\.(avif|webp|png|jpe?g|gif|bmp)$/i.test(f.name));
    if (!got.length) return;
    const next = got.map((file) => ({ file, preview: URL.createObjectURL(file) }));
    onChange(many ? [...pictures, ...next].slice(0, 60) : next.slice(0, 1));
  };
  const held = many ? undefined : pictures[0];
  return (
    <div className={"pic-place " + what}>
      <h4>{label}</h4>
      <div
        className={"pic-drop" + (over ? " over" : "") + (held ? " held" : "")}
        role="button"
        tabIndex={0}
        onClick={() => !busy && input.current?.click()}
        onKeyDown={(e) => (e.key === "Enter" || e.key === " ") && input.current?.click()}
        onDragOver={(e) => {
          e.preventDefault();
          setOver(true);
        }}
        onDragLeave={() => setOver(false)}
        onDrop={(e) => {
          e.preventDefault();
          setOver(false);
          if (!busy) take(e.dataTransfer.files);
        }}
      >
        {held && "preview" in held ? (
          <img src={held.preview} alt="" />
        ) : held && "url" in held ? (
          <span className="muted small-note">From the web: {held.url}</span>
        ) : (
          <>
            <strong>{over ? "Release to use it" : many ? "Drop pictures here" : "Drop a picture here"}</strong>
            <span className="muted small-note">or click to choose {many ? "some" : "one"} from this computer</span>
          </>
        )}
        <input
          ref={input}
          type="file"
          accept="image/*,.avif"
          multiple={many}
          hidden
          onChange={(e) => {
            take(e.target.files);
            e.target.value = "";
          }}
        />
      </div>
      {many && pictures.length > 0 && (
        <div className="pic-grid banner">
          {pictures.map((p, i) => (
            <button key={i} type="button" className="pic-cell" title="Remove" disabled={busy} onClick={() => onChange(pictures.filter((_, k) => k !== i))}>
              {"preview" in p ? <img src={p.preview} alt="" /> : <span className="muted small-note">{p.url}</span>}
            </button>
          ))}
        </div>
      )}
      <div className="pic-url">
        <input value={url} onChange={(e) => setUrl(e.target.value)} placeholder="or its web address: https://…" aria-label={`${label}: web address`} />
        <button
          type="button"
          disabled={busy || !looksLikePage(url)}
          onClick={() => {
            onChange(many ? [...pictures, { url: url.trim() }] : [{ url: url.trim() }]);
            setUrl("");
          }}
        >
          {many ? "Add" : "Use"}
        </button>
        {!many && held && (
          <button type="button" disabled={busy} onClick={() => onChange([])}>
            Remove
          </button>
        )}
      </div>
    </div>
  );
}

/** A game added by hand: its pictures and every field, sent when "Add game" is pressed. */
function ManualAdd({ source, onBack, onClose, onAdded }: { source: string; onBack: () => void; onClose: () => void; onAdded: (g: Game) => void }) {
  const client = useClient();
  const blank: Draft = { ...draftOf({ title: "", developers: [], description: "", engine: "", category: "game", progress: "not-started", tags: [], rating: 0, favourite: false, disliked: false, version: "", your_version: "", sources: [], links: [], launch: "", notes: "" } as unknown as Game) };
  const [d, setD] = useState<Draft>({ ...blank, sources: looksLikePage(source) ? source.trim() : "" });
  const [cover, setCover] = useState<NewPicture[]>([]);
  const [banner, setBanner] = useState<NewPicture[]>([]);
  const [shots, setShots] = useState<NewPicture[]>([]);
  const [problems, setProblems] = useState<string[]>([]);
  const [added, setAdded] = useState<Game | null>(null);
  const set = <K extends keyof Draft>(k: K, v: Draft[K]) => setD((x) => ({ ...x, [k]: v }));
  const save = useMutation({
    mutationFn: async () => {
      const body = { ...bodyOf(blank, d), title: d.title.trim(), category: d.category, progress: d.progress } as GameBody;
      let g = await client.addGame(body);
      const wrong: string[] = [];
      const send = async (what: "cover" | "banner" | "screenshot", p: NewPicture) => {
        try {
          if ("url" in p) g = await client.setGamePictureFrom(g.id, { what, image: "", url: p.url });
          else if (what === "cover") g = await client.setGameCover(g.id, p.file);
          else if (what === "banner") g = await client.setGameBanner(g.id, p.file);
          else g = await client.addGameScreenshot(g.id, p.file);
        } catch (e) {
          wrong.push(`${what === "screenshot" ? "a gallery picture" : what}: ${(e as Error).message}`);
        }
      };
      for (const p of cover) await send("cover", p);
      for (const p of banner) await send("banner", p);
      for (const p of shots) await send("screenshot", p);
      return { g, wrong };
    },
    onSuccess: ({ g, wrong }) => {
      // a refused picture is said here before the game opens
      if (wrong.length) {
        setProblems(wrong);
        setAdded(g);
      } else onAdded(g);
    },
  });
  const busy = save.isPending;
  return (
    <div className="modal" role="presentation" onMouseDown={(e) => e.target === e.currentTarget && !busy && !added && onClose()}>
      <form
        className="dialog manual-add"
        role="dialog"
        aria-label="Add a game by hand"
        onSubmit={(e) => {
          e.preventDefault();
          if (d.title.trim() && !busy) save.mutate();
        }}
      >
        <div className="dialog-head">
          <strong>Add a game by hand</strong>
        </div>
        <div className="manual-body">
          <h3>Pictures</h3>
          <div className="manual-pictures">
            <PicturePlace what="cover" label="Cover" pictures={cover} onChange={setCover} busy={busy} />
            <PicturePlace what="banner" label="Banner" pictures={banner} onChange={setBanner} busy={busy} />
          </div>
          <PicturePlace what="screenshot" label="Gallery" pictures={shots} onChange={setShots} busy={busy} />
          <p className="muted small-note">Pictures from this computer are sent when the game is added; web addresses are fetched by the server, through your network routes.</p>
          <h3>Details</h3>
          <label className="games-label">
            Title (needed)
            <input autoFocus value={d.title} onChange={(e) => set("title", e.target.value)} />
          </label>
          <label className="games-label">
            Developers
            <input value={d.developers} onChange={(e) => set("developers", e.target.value)} placeholder="Comma-separated" />
          </label>
          <div className="row games-row">
            <label className="games-label">
              Status
              <Select value={d.progress} onChange={(e) => set("progress", e.target.value)}>
                {PROGRESS.map((p, i) => (
                  <option key={p} value={p}>
                    {PROGRESS_SAID[i]}
                  </option>
                ))}
              </Select>
            </label>
            <label className="games-label">
              Category
              <Select value={d.category} onChange={(e) => set("category", e.target.value)}>
                {CATEGORIES.map((c, i) => (
                  <option key={c} value={c}>
                    {CATEGORIES_SAID[i]}
                  </option>
                ))}
              </Select>
            </label>
            <label className="games-label">
              Engine
              <input value={d.engine} onChange={(e) => set("engine", e.target.value)} placeholder="Ren'Py, Unity, RPGM…" />
            </label>
          </div>
          <div className="row games-row">
            <label className="games-label">
              Latest version
              <input value={d.version} onChange={(e) => set("version", e.target.value)} />
            </label>
            <label className="games-label">
              Installed version
              <input value={d.your_version} onChange={(e) => set("your_version", e.target.value)} />
            </label>
            <label className="games-label">
              Launch executable
              <input value={d.launch} onChange={(e) => set("launch", e.target.value)} placeholder="Game.exe" />
            </label>
          </div>
          <div className="row games-row">
            <label className="games-label">
              Rating: {d.rating > 0 ? `${d.rating.toFixed(1)} / 5` : "Unrated"}
              <input type="range" min={0} max={5} step={0.5} value={d.rating} onChange={(e) => set("rating", Number(e.target.value))} />
            </label>
            <label className="row">
              <input type="checkbox" checked={d.favourite} onChange={(e) => set("favourite", e.target.checked)} /> Favorite
            </label>
            <label className="row">
              <input type="checkbox" checked={d.disliked} onChange={(e) => set("disliked", e.target.checked)} /> Disliked
            </label>
          </div>
          <label className="games-label">
            Description
            <textarea rows={4} value={d.description} onChange={(e) => set("description", e.target.value)} />
          </label>
          <label className="games-label">
            Tags
            <TagListInput games stored value={d.tags} onChange={(t) => set("tags", t)} placeholder="Space-separated tags (use _ for spaces)" />
          </label>
          <label className="games-label">
            Source pages (one per line)
            <textarea rows={2} value={d.sources} onChange={(e) => set("sources", e.target.value)} placeholder="https://f95zone.to/threads/…" />
          </label>
          <label className="games-label">
            Download URLs (one per line)
            <textarea rows={2} value={d.links} onChange={(e) => set("links", e.target.value)} />
          </label>
          <label className="games-label">
            Notes
            <textarea rows={2} value={d.notes} onChange={(e) => set("notes", e.target.value)} />
          </label>
        </div>
        {save.error && <p className="error">{String((save.error as Error).message)}</p>}
        {problems.length > 0 && <p className="error">The game was added, but not every picture: {problems.join("; ")}</p>}
        {added ? (
          <div className="dialog-actions">
            <span className="spacer" />
            <button type="button" className="primary" onClick={() => onAdded(added)}>
              Open the game
            </button>
          </div>
        ) : (
        <div className="dialog-actions">
          <button type="button" disabled={busy} onClick={onBack}>
            Back
          </button>
          <span className="spacer" />
          {busy && <span className="muted small-note">Adding it and sending its pictures…</span>}
          <button type="button" disabled={busy} onClick={onClose}>
            Cancel
          </button>
          <button className="primary" type="submit" disabled={busy || !d.title.trim()}>
            Add game
          </button>
        </div>
        )}
      </form>
    </div>
  );
}

/** The cover/banner chooser: the pictures kept for the game (a press sets
 * it), a place to drop a picture from this computer, and a web address the
 * server fetches through the network routes. */
function PictureChooser({ id, what, current, onClose, onSaved }: { id: number; what: "cover" | "banner"; current: string; onClose: () => void; onSaved: (g: Game) => void }) {
  const client = useClient();
  const kept = useQuery({ queryKey: ["game-pictures", id], queryFn: () => client.gamePictures(id) });
  const [url, setUrl] = useState("");
  const [over, setOver] = useState(false);
  const done = (next: Game) => {
    onSaved(next);
    onClose();
  };
  const pick = useMutation({ mutationFn: (image: string) => client.setGamePictureFrom(id, { what, image, url: "" }), onSuccess: done });
  const fromUrl = useMutation({ mutationFn: (u: string) => client.setGamePictureFrom(id, { what, image: "", url: u }), onSuccess: done });
  const upload = useMutation({ mutationFn: (f: Blob) => (what === "cover" ? client.setGameCover(id, f) : client.setGameBanner(id, f)), onSuccess: done });
  const busy = pick.isPending || fromUrl.isPending || upload.isPending;
  const err = pick.error ?? fromUrl.error ?? upload.error;
  const title = what === "cover" ? "Choose the cover" : "Choose the banner";
  const fileInput = useRef<HTMLInputElement>(null);
  return (
    <div className="modal" role="presentation" onMouseDown={(e) => e.target === e.currentTarget && !busy && onClose()}>
      <div className="dialog pic-chooser" role="dialog" aria-label={title}>
        <div className="dialog-head">
          <strong>{title}</strong>
        </div>
        <h4>Pictures kept for this game</h4>
        {kept.isLoading && <p className="muted small-note">Loading…</p>}
        {kept.error && <p className="error">{String((kept.error as Error).message)}</p>}
        {kept.data && kept.data.length === 0 && <p className="muted small-note">None yet: drop one below or give its web address.</p>}
        {kept.data && kept.data.length > 0 && (
          <div className={"pic-grid " + what}>
            {kept.data.map((name) => (
              <button
                key={name}
                type="button"
                className={"pic-cell" + (name === current ? " current" : "")}
                title={name === current ? "In use now" : "Use this one"}
                disabled={busy || name === current}
                onClick={() => pick.mutate(name)}
              >
                <img src={client.gameImageUrl(name)} alt="" loading="lazy" />
              </button>
            ))}
          </div>
        )}
        <div
          className={"pic-drop" + (over ? " over" : "")}
          role="button"
          tabIndex={0}
          onClick={() => fileInput.current?.click()}
          onKeyDown={(e) => (e.key === "Enter" || e.key === " ") && fileInput.current?.click()}
          onDragOver={(e) => {
            e.preventDefault();
            setOver(true);
          }}
          onDragLeave={() => setOver(false)}
          onDrop={(e) => {
            e.preventDefault();
            setOver(false);
            const f = e.dataTransfer.files[0];
            if (f && !busy) upload.mutate(f);
          }}
        >
          <strong>{over ? "Release to use this picture" : "Drop a picture here"}</strong>
          <span className="muted small-note">or click to pick one from this computer</span>
          <input
            ref={fileInput}
            type="file"
            accept="image/*"
            hidden
            onChange={(e) => {
              const f = e.target.files?.[0];
              if (f && !busy) upload.mutate(f);
              e.target.value = "";
            }}
          />
        </div>
        <h4>Or its web address</h4>
        <form
          className="pic-url"
          onSubmit={(e) => {
            e.preventDefault();
            if (url.trim().startsWith("http") && !busy) fromUrl.mutate(url.trim());
          }}
        >
          <input value={url} onChange={(e) => setUrl(e.target.value)} placeholder="https://…/picture.png" aria-label="Picture's web address" />
          <button type="submit" className="primary" disabled={busy || !url.trim().startsWith("http")}>
            {fromUrl.isPending ? "Fetching…" : "Use"}
          </button>
        </form>
        <p className="muted small-note">The server fetches it through your network routes, the same way it reads the game's sites.</p>
        {err && <p className="error">{String((err as Error).message)}</p>}
        <div className="dialog-actions">
          <button type="button" disabled={busy} onClick={onClose}>
            Close
          </button>
          {busy && <span className="muted small-note">Setting it…</span>}
        </div>
      </div>
    </div>
  );
}

function GameView({ id, active, onStatus, onBack }: { id: number; active: boolean; onStatus: (s: string) => void; onBack: () => void }) {
  const client = useClient();
  const qc = useQueryClient();
  const game = useQuery({ queryKey: ["game", id], queryFn: () => client.game(id) });
  const [draft, setDraft] = useState<Draft | null>(null);
  const [editing, setEditing] = useState(false);
  const [uploadingFolder, setUploadingFolder] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [bad, setBad] = useState(false);
  const [dropping, setDropping] = useState(false);
  const [choosing, setChoosing] = useState<"cover" | "banner" | null>(null);
  const g = game.data;
  // where its files are, asked again whenever the game changes
  const place = useQuery({ queryKey: ["game-place", id, g?.folder, g?.updated_ms, g?.size_bytes], queryFn: () => client.gamePlace(id), enabled: !!g });
  // whether game files are kept in storage; read as on if the settings cannot be read
  const storageOff = useQuery({ queryKey: ["nexus-settings"], queryFn: () => client.nexusSettings(), retry: false }).data?.storage_off ?? false;
  const shown = useRef<Draft | null>(null);
  useEffect(() => {
    if (!g) return;
    const next = draftOf(g);
    const before = shown.current;
    setDraft((d) => (d === null || before === null || JSON.stringify(d) === JSON.stringify(before) ? next : d));
    shown.current = next;
  }, [g]);
  useEffect(() => {
    if (active && g) onStatus(`${g.title} · ${hours(g.play_seconds)}`);
  }, [active, g, onStatus]);
  const saved = (next: Game) => {
    qc.setQueryData(["game", id], next);
    qc.invalidateQueries({ queryKey: ["games"] });
    setEditing(false);
  };
  const save = useMutation({ mutationFn: (body: GameBody) => client.editGame(id, body), onSuccess: saved });
  const cover = useMutation({ mutationFn: (f: Blob) => client.setGameCover(id, f), onSuccess: saved });
  const refetch = useMutation({
    mutationFn: () => client.nexusCheck([id], true),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["nexus-tasks"] }),
  });
  const remove = useMutation({
    mutationFn: () => client.deleteGame(id, bad),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ["games"] });
      onBack();
    },
  });
  const was = useMemo(() => (g ? draftOf(g) : null), [g]);
  if (game.error) return <p className="error games-page">{String((game.error as Error).message)}</p>;
  if (!g || !draft || !was) return <p className="muted games-page">Loading game…</p>;
  const dirty = JSON.stringify(was) !== JSON.stringify(draft);
  const set = <K extends keyof Draft>(k: K, v: Draft[K]) => setDraft({ ...draft, [k]: v });
  const remote = g.cover.includes("://");
  const statusLabel = PROGRESS_SAID[Math.max(0, PROGRESS.indexOf(g.progress))] ?? g.progress;
  const categoryLabel = CATEGORIES_SAID[Math.max(0, CATEGORIES.indexOf(g.category))] ?? g.category;
  return (
    <div className="games-page">
      <div className="games-head">
        <button onClick={onBack}>‹ Library</button>
        {editing ? (
          <>
            <button className="primary" disabled={!dirty || save.isPending} onClick={() => save.mutate(bodyOf(was, draft))}>
              {save.isPending ? "Saving…" : "Save"}
            </button>
            <button
              disabled={save.isPending}
              onClick={() => {
                setDraft(was);
                setEditing(false);
              }}
            >
              Cancel
            </button>
            <button className="danger" onClick={() => setDeleting(true)}>
              Delete
            </button>
          </>
        ) : (
          <>
            {g.sources.length > 0 && (
              <button disabled={refetch.isPending} onClick={() => refetch.mutate()} title="Re-fetch images and metadata from source URLs">
                {refetch.isPending ? "Refetching…" : "Refetch metadata"}
              </button>
            )}
            <button className="game-dl-btn" onClick={() => setEditing(true)}>
              <EditIcon size={14} />
              <span>Edit</span>
            </button>
          </>
        )}
      </div>
      {choosing && (
        <PictureChooser
          id={id}
          what={choosing}
          current={choosing === "cover" ? g.cover : g.banner}
          onClose={() => setChoosing(null)}
          onSaved={(next) => {
            // only the pictures change: an edit under way stays open
            qc.setQueryData(["game", id], next);
            qc.invalidateQueries({ queryKey: ["games"] });
            qc.invalidateQueries({ queryKey: ["game-pictures", id] });
          }}
        />
      )}
      {(save.error || cover.error || refetch.error) && (
        <p className="error">{String(((save.error ?? cover.error ?? refetch.error) as Error).message)}</p>
      )}
      <div className="game-page">
        <div className={"game-side" + (draft.favourite ? " is-fav" : "")}>
          <div className="game-cover-wrap">
            <div
              className={"game-cover big" + (dropping ? " dropping" : "")}
              onDragOver={(e) => {
                e.preventDefault();
                setDropping(true);
              }}
              onDragLeave={() => setDropping(false)}
              onDrop={(e) => {
                e.preventDefault();
                setDropping(false);
                const f = e.dataTransfer.files[0];
                if (f) cover.mutate(f);
              }}
            >
              {g.cover && !remote ? (
                <img src={client.gameImageUrl(g.cover)} alt="" />
              ) : (
                <span className="game-cover-title">{remote ? "Remote cover pending fetch" : "No cover"}</span>
              )}
            </div>
            {editing && (
              <button type="button" className="pic-pen" title="Choose the cover" aria-label="Choose the cover" onClick={() => setChoosing("cover")}>
                <EditIcon size={15} />
              </button>
            )}
          </div>
          {editing && (
            <div className="game-banner-edit">
              {g.banner && !g.banner.includes("://") ? <img src={client.gameImageUrl(g.banner)} alt="" /> : <span className="muted small-note">No banner</span>}
              <button type="button" className="pic-pen" title="Choose the banner" aria-label="Choose the banner" onClick={() => setChoosing("banner")}>
                <EditIcon size={15} />
              </button>
            </div>
          )}
          {editing && <p className="muted small-note">Press the pen on the cover or the banner to choose its picture.</p>}
          <p className="small">
            <b>{hours(g.play_seconds)}</b>
          </p>
          {(() => {
            // the page's one big action: files in storage can be downloaded, otherwise uploaded
            const archive = g.archives.find((a) => a.kind === "release") ?? g.archives.find((a) => a.kind === "your-copy");
            if (archive)
              return (
                <button className="primary" onClick={() => openTab(client.gameArchiveUrl(g.id, archive.name))} title={"Download " + archive.name}>
                  Download game
                </button>
              );
            // storage off: games are installed from a folder or archive by the desktop app
            if (storageOff) return <p className="muted small-note">Storage is off: install this game from the desktop app.</p>;
            if (place.data && !(place.data.assigned && place.data.exists))
              return (
                <button className="primary" onClick={() => setUploadingFolder(true)} title="Upload the game's folder to storage">
                  Upload to storage
                </button>
              );
            return null;
          })()}
          {place.data?.assigned && <p className="muted small-note">Folder: {place.data.path}</p>}
          {g.size_bytes > 0 && <p className="muted small-note">Size: {(g.size_bytes / 1e9).toFixed(1)} GB</p>}
          {editing && g.hand_edited.length > 0 && <p className="muted small-note">Manually edited: {g.hand_edited.join(", ")}</p>}
        </div>
        <div className="game-main">
          {editing ? (
            <>
              <div className="card games-fields">
                <h3>Details</h3>
                <label className="games-label">
                  Title
                  <input value={draft.title} onChange={(e) => set("title", e.target.value)} />
                </label>
                <label className="games-label">
                  Developers
                  <input value={draft.developers} onChange={(e) => set("developers", e.target.value)} placeholder="Comma-separated" />
                </label>
                <div className="row games-row">
                  <label className="games-label">
                    Status
                    <Select value={draft.progress} onChange={(e) => set("progress", e.target.value)}>
                      {PROGRESS.map((p, i) => (
                        <option key={p} value={p}>
                          {PROGRESS_SAID[i]}
                        </option>
                      ))}
                    </Select>
                  </label>
                  <label className="games-label">
                    Category
                    <Select value={draft.category} onChange={(e) => set("category", e.target.value)}>
                      {CATEGORIES.map((c, i) => (
                        <option key={c} value={c}>
                          {CATEGORIES_SAID[i]}
                        </option>
                      ))}
                    </Select>
                  </label>
                  <label className="games-label">
                    Engine
                    <input value={draft.engine} onChange={(e) => set("engine", e.target.value)} placeholder="Ren'Py, Unity, RPGM…" />
                  </label>
                </div>
                <div className="row games-row">
                  <label className="games-label">
                    Rating: {draft.rating > 0 ? `${draft.rating.toFixed(1)} / 5` : "Unrated"}
                    <input type="range" min={0} max={5} step={0.5} value={draft.rating} onChange={(e) => set("rating", Number(e.target.value))} />
                  </label>
                  <label className="row">
                    <input type="checkbox" checked={draft.favourite} onChange={(e) => set("favourite", e.target.checked)} /> Favorite
                  </label>
                  <label className="row">
                    <input type="checkbox" checked={draft.disliked} onChange={(e) => set("disliked", e.target.checked)} /> Disliked
                  </label>
                </div>
              </div>
              <div className="card games-fields">
                <div className="row">
                  <h3>Versions</h3>
                  {hasUpdate(g) && <span className="chip active">Update available</span>}
                </div>
                <div className="row games-row">
                  <label className="games-label">
                    Latest version
                    <input value={draft.version} onChange={(e) => set("version", e.target.value)} />
                  </label>
                  <label className="games-label">
                    Installed version
                    <input value={draft.your_version} onChange={(e) => set("your_version", e.target.value)} />
                  </label>
                </div>
                <p className="muted small-note">Installed version is not overwritten by update checks.</p>
              </div>
            </>
          ) : (
            <div className="card games-fields">
              <div className="row">
                <h2 className="games-h" style={{ margin: 0 }}>
                  {g.title}
                </h2>
                {hasUpdate(g) && <span className="chip active">Update available</span>}
                {g.disliked && <span className="chip warn">Disliked</span>}
              </div>
              <div className="games-detail-grid">
                <div>
                  <span className="muted small">Status</span>
                  <div>{statusLabel}</div>
                </div>
                <div>
                  <span className="muted small">Category</span>
                  <div>{categoryLabel}</div>
                </div>
                {g.developers.length > 0 && (
                  <div>
                    <span className="muted small">Developer</span>
                    <div>{g.developers.join(", ")}</div>
                  </div>
                )}
                {g.engine && (
                  <div>
                    <span className="muted small">Engine</span>
                    <div>{prettyEngine(g.engine)}</div>
                  </div>
                )}
                {g.rating > 0 && (
                  <div>
                    <span className="muted small">Rating</span>
                    <div>{g.rating.toFixed(1)} / 5</div>
                  </div>
                )}
                {g.your_version && (
                  <div>
                    <span className="muted small">Installed version</span>
                    <div>{g.your_version}</div>
                  </div>
                )}
                {g.version && (
                  <div>
                    <span className="muted small">Latest version</span>
                    <div>{g.version}</div>
                  </div>
                )}
                {g.launch && (
                  <div>
                    <span className="muted small">Launch executable</span>
                    <div>{g.launch}</div>
                  </div>
                )}
              </div>
            </div>
          )}
          <Releases g={g} active={active} onGame={saved} place={place.data} onReupload={() => setUploadingFolder(true)} />
          {(editing || g.tags.length > 0) && (
            <div className="card games-fields">
              <h3>Tags</h3>
              {editing && <TagListInput games stored value={draft.tags} onChange={(t) => set("tags", t)} placeholder="Space-separated tags (use _ for spaces)" />}
              <div className="games-chips">
                {(editing ? draft.tags : g.tags).map((t) => (
                  <span key={t} className="tag-chip" style={tagStyle(t)}>
                    {t}
                  </span>
                ))}
              </div>
              {editing && <p className="muted small-note">Use collection:&lt;name&gt; to add to a collection.</p>}
            </div>
          )}
          {(editing || g.sources.length > 0 || g.links.length > 0) && (
            <div className="card games-fields">
              <h3>Sources</h3>
              {editing && (
                <label className="games-label">
                  Source URLs (one per line)
                  <textarea rows={3} value={draft.sources} onChange={(e) => set("sources", e.target.value)} placeholder="https://f95zone.to/threads/…" />
                </label>
              )}
              {g.sources.length > 0 && (
                <div className="games-chips">
                  {g.sources.map((s) => (
                    <a key={s.url} className={"game-site-chip " + siteClass(s.site)} href={s.url} target="_blank" rel="noreferrer noopener" title={s.url}>
                      <span>{s.id ? `${s.site} · ${s.id}` : s.site}</span>
                      <ExternalIcon size={11} />
                    </a>
                  ))}
                </div>
              )}
              {editing ? (
                <>
                  <label className="games-label">
                    Download URLs (one per line)
                    <textarea rows={2} value={draft.links} onChange={(e) => set("links", e.target.value)} placeholder="https://…" />
                  </label>
                  <label className="games-label">
                    Launch executable
                    <input value={draft.launch} onChange={(e) => set("launch", e.target.value)} placeholder="Game.exe" />
                  </label>
                </>
              ) : (
                g.links.length > 0 && (
                  <div className="games-chips">
                    {g.links.map((l) => (
                      <a key={l} className="chip" href={l} target="_blank" rel="noreferrer noopener">
                        {l}
                      </a>
                    ))}
                  </div>
                )
              )}
            </div>
          )}
          {editing ? (
            <div className="card games-fields">
              <h3>Description</h3>
              <textarea rows={6} value={draft.description} onChange={(e) => set("description", e.target.value)} placeholder="Game description" />
              <h3>Notes</h3>
              <textarea rows={4} value={draft.notes} onChange={(e) => set("notes", e.target.value)} placeholder="Personal notes" />
            </div>
          ) : (
            (g.description.trim() || g.notes.trim()) && (
              <div className="card games-fields">
                {g.description.trim() && (
                  <>
                    <h3>Description</h3>
                    <p className="small-note" style={{ whiteSpace: "pre-wrap" }}>
                      {g.description.trim()}
                    </p>
                  </>
                )}
                {g.notes.trim() && (
                  <>
                    <h3>Notes</h3>
                    <p className="small-note" style={{ whiteSpace: "pre-wrap" }}>
                      {g.notes.trim()}
                    </p>
                  </>
                )}
              </div>
            )
          )}
        </div>
      </div>
      {deleting && (
        <ConfirmDialog
          title={`Delete “${g.title}”?`}
          body={"This deletes the game for good: its folder in the game library on the server, its saves and archives kept there, and its page in Nexus. An install on a PC is deleted only from the desktop app." + (g.disliked ? " It is marked Disliked, so Nexus will remember it as a bad game and refuse to add it again." : " You can add it again later.")}
          confirmLabel="Delete"
          pending={remove.isPending}
          onConfirm={() => remove.mutate()}
          onCancel={() => {
            setDeleting(false);
            setBad(false);
          }}
        >
          {!g.disliked && (
            <label className="inline" title="Nexus then refuses to add it again: from its page, a friend's library or an import">
              <input type="checkbox" checked={bad} onChange={(e) => setBad(e.target.checked)} />
              It is a bad game: do not add it again
            </label>
          )}
        </ConfirmDialog>
      )}
      {uploadingFolder && (
        <UploadNasDialog
          g={g}
          place={place.data}
          onUploaded={(next) => {
            saved(next);
            setUploadingFolder(false);
          }}
          onClose={() => setUploadingFolder(false)}
        />
      )}
    </div>
  );
}

function UploadNasDialog({ g, place, onUploaded, onClose }: { g: Game; place: GameFolder | undefined; onUploaded: (next: Game) => void; onClose: () => void }) {
  const into = place?.assigned ? place.path : place ? `a new folder in ${place.library}` : "the game library";
  const client = useClient();
  const [files, setFiles] = useState<File[]>([]);
  const [version, setVersion] = useState(g.version);
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState("");
  const [error, setError] = useState<string | null>(null);
  const folderRef = useRef<HTMLInputElement>(null);

  const run = async () => {
    if (files.length === 0) return;
    setBusy(true);
    setError(null);
    try {
      for (let i = 0; i < files.length; i++) {
        const f = files[i];
        const raw = (f as File & { webkitRelativePath?: string }).webkitRelativePath || f.name;
        const parts = raw.split("/").filter(Boolean);
        const rel = parts.length > 1 ? parts.slice(1).join("/") : parts[0];
        setProgress(`Uploading ${i + 1} / ${files.length}: ${rel}`);
        await client.putGameFolderFile(g.id, rel, f);
      }
      setProgress("Measuring the folder…");
      const next = await client.finishGameFolder(g.id, version.trim());
      onUploaded(next);
    } catch (e) {
      setError(String((e as Error).message));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="modal" role="presentation" onMouseDown={(e) => e.target === e.currentTarget && !busy && onClose()}>
      <div className="dialog" role="dialog" aria-label="Add game files">
        <div className="dialog-head">
          <strong>Add game files</strong>
        </div>
        <p className="small-note">Select the game's folder to upload into {into}. The desktop app also takes a .zip, .7z or .rar archive and unpacks it.</p>
        <input
          ref={folderRef}
          type="file"
          multiple
          webkitdirectory=""
          style={{ display: "none" }}
          onChange={(e) => {
            const list = Array.from(e.target.files ?? []);
            setFiles(list);
            setError(null);
          }}
        />
        <button type="button" disabled={busy} onClick={() => folderRef.current?.click()}>
          {files.length > 0 ? `${files.length} files selected — change folder…` : "Select folder…"}
        </button>
        <label className="games-label">
          Version (optional)
          <input value={version} onChange={(e) => setVersion(e.target.value)} placeholder="e.g. v1.2" />
        </label>
        {progress && <p className="small-note muted">{progress}</p>}
        {error && <p className="error small-note">{error}</p>}
        <div className="dialog-actions">
          <span className="spacer" />
          <button disabled={busy} onClick={onClose}>
            Cancel
          </button>
          <button className="primary" disabled={busy || files.length === 0} onClick={run}>
            {busy ? "Uploading…" : "Upload"}
          </button>
        </div>
      </div>
    </div>
  );
}

/** A game's releases and their links, its files and archives on the server, and the queue's work on it. */
function Releases({
  g,
  active,
  onGame,
  place,
  onReupload,
}: {
  g: Game;
  active: boolean;
  onGame: (g: Game) => void;
  place: GameFolder | undefined;
  onReupload: () => void;
}) {
  const client = useClient();
  const qc = useQueryClient();
  const tasks = useTasks(active);
  const [said, setSaid] = useState<{ text: string; bad: boolean } | null>(null);
  const [confirm, setConfirm] = useState<string | null>(null);
  const [ownVersion, setOwnVersion] = useState(g.version);
  const mine = (tasks.data?.tasks ?? []).filter((t) => t.games.includes(g.id) && live(t));
  // a task of this game that finishes: the game is read again
  const finished = (tasks.data?.tasks ?? []).filter((t) => t.games.includes(g.id) && t.state === "done").map((t) => t.id).join(",");
  useEffect(() => {
    if (finished) qc.invalidateQueries({ queryKey: ["game", g.id] });
  }, [finished, g.id, qc]);
  const queued = (t: NexusTask) => {
    setSaid({ text: `Queued: ${t.title}`, bad: false });
    qc.invalidateQueries({ queryKey: ["nexus-tasks"] });
  };
  const failed = (e: unknown) => setSaid({ text: String((e as Error).message), bad: true });
  const check = useMutation({ mutationFn: () => client.nexusCheck([g.id], false), onSuccess: queued, onError: failed });
  const refetch = useMutation({ mutationFn: () => client.nexusCheck([g.id], true), onSuccess: queued, onError: failed });
  const download = useMutation({ mutationFn: (v: { version: string; url: string }) => client.nexusDownload(g.id, v.version, v.url), onSuccess: queued, onError: failed });
  const remove = useMutation({ mutationFn: (name: string) => client.deleteGameArchive(g.id, name), onSuccess: onGame, onError: failed });
  const upload = useMutation({
    mutationFn: (f: File) => client.putGameArchive(g.id, f, ownVersion.trim()),
    onSuccess: (next) => {
      setSaid({ text: "Uploaded the archive.", bad: false });
      onGame(next);
    },
    onError: failed,
  });
  const checking = mine.some((t) => t.kind === "check");
  return (
    <div className="card games-fields">
      <div className="row">
        <h3>Releases & Downloads</h3>
        <button className="small" disabled={g.sources.length === 0 || checking || check.isPending} onClick={() => check.mutate()} title="Check source URLs for updates">
          {checking ? "Checking…" : "Check for updates"}
        </button>
        {g.sources.length > 0 && (
          <button
            className="small"
            disabled={checking || refetch.isPending}
            onClick={() => refetch.mutate()}
            title="Re-download cover, banner, screenshots, and metadata from source URLs"
          >
            {checking ? "Refetching…" : "Refetch images & metadata"}
          </button>
        )}
      </div>
      {g.sources.length === 0 && (
        <p className="muted small-note">Add a source URL (click Edit) to check F95zone, itch.io, DLsite, or TFGamesSite for updates.</p>
      )}
      {mine.map((t) => (
        <div key={t.id}>
          <p className="small-note">
            {t.title}: {t.message || t.state}
          </p>
          {t.kind === "download" && t.total > 0 && <progress className="games-progress" max={t.total} value={t.done} />}
        </div>
      ))}
      {said && <p className={said.bad ? "error small-note" : "small-note"}>{said.text}</p>}
      {g.releases.slice(0, 6).map((r, i) => (
        <div key={r.version + i} className="game-release">
          <div className="row">
            <b>{r.version || "Release"}</b>
            {r.date_ms !== null && <span className="muted small">{day(r.date_ms)}</span>}
            {i === 0 && hasUpdate(g) && <span className="chip active">Update available</span>}
          </div>
          {r.notes && <p className="muted small-note">{r.notes.slice(0, 400)}</p>}
          {r.links.map((l) => (
            <div key={l.url} className="row game-link">
              <span className="chip">{l.platform}</span>
              <span className="small" title={l.url}>
                {l.label || l.host}
              </span>
              {l.how === "nas" ? (
                <button className="small" onClick={() => download.mutate({ version: r.version, url: l.url })}>
                  Download to server
                </button>
              ) : (
                <button className="small" onClick={() => openTab(l.url)} title="Download in browser, then upload below">
                  Open in browser
                </button>
              )}
            </div>
          ))}
        </div>
      ))}
      <h3>Game files</h3>
      {!place ? (
        <p className="muted small-note">Looking for the game's files…</p>
      ) : place.exists ? (
        <p className="muted small-note">
          In {place.path}
          {g.size_bytes > 0 ? ` (${size(Number(g.size_bytes))})` : ""}
        </p>
      ) : place.assigned ? (
        <p className="error small-note">Does not exist in {place.path}</p>
      ) : (
        <p className="muted small-note">No game files in {place.library} yet.</p>
      )}
      {place?.assigned && (
        <div className="row">
          <button className="small" onClick={onReupload} title="Upload the game's files again, over what is there">
            Re-upload to {place.path}
          </button>
        </div>
      )}
      <h3>Archives</h3>
      {g.archives.length === 0 && <p className="muted small-note">No archives saved yet.</p>}
      {g.archives.map((a) => (
        <div key={a.name} className="row game-link">
          <span className={a.kind === "release" ? "chip" : "chip active"}>{a.kind === "saves" ? "Your saves" : a.kind === "your-copy" ? "Backup" : "Release"}</span>
          <b className="small">{a.name}</b>
          <span className="muted small">
            {a.version || "Unknown version"} · {size(Number(a.size_bytes))}
          </span>
          <button className="small" onClick={() => openTab(client.gameArchiveUrl(g.id, a.name))}>
            Download
          </button>
          {confirm === a.name ? (
            <>
              <button className="small danger" onClick={() => remove.mutate(a.name)}>
                Confirm delete
              </button>
              <button className="small" onClick={() => setConfirm(null)}>
                Cancel
              </button>
            </>
          ) : (
            <button className="small" onClick={() => setConfirm(a.name)}>
              Delete
            </button>
          )}
        </div>
      ))}
      <div className="row games-row">
        <label className="games-label">
          Upload local archive
          <input type="file" disabled={upload.isPending} onChange={(e) => e.target.files?.[0] && upload.mutate(e.target.files[0])} />
        </label>
        <label className="games-label">
          Version
          <input value={ownVersion} onChange={(e) => setOwnVersion(e.target.value)} />
        </label>
      </div>
      {upload.isPending && <p className="muted small-note">Uploading…</p>}
      {g.install && (
        <p className="muted small-note">
          Installed on {g.install.pc} (v{g.install.version || "unknown"}) in {g.install.folder}.
        </p>
      )}
    </div>
  );
}

/** Nexus's downloads: the queue on the server, and its settings. */
function Downloads({ active, onStatus, onBack }: { active: boolean; onStatus: (s: string) => void; onBack: () => void }) {
  const client = useClient();
  const qc = useQueryClient();
  const tasks = useTasks(active);
  const [said, setSaid] = useState<{ text: string; bad: boolean } | null>(null);
  const all = tasks.data?.tasks ?? [];
  const now = all.filter((t) => t.state === "running");
  const next = all.filter((t) => t.state === "queued" || t.state === "paused" || t.state === "waiting");
  const done = all.filter((t) => t.state === "done" || t.state === "failed" || t.state === "cancelled");
  useEffect(() => {
    if (active) onStatus(now.length + next.length === 0 ? "nothing running" : `${now.length + next.length} running or waiting`);
  }, [active, now.length, next.length, onStatus]);
  const refresh = () => qc.invalidateQueries({ queryKey: ["nexus-tasks"] });
  const failed = (e: unknown) => setSaid({ text: String((e as Error).message), bad: true });
  const control = useMutation({ mutationFn: (v: { id: number; what: "pause" | "resume" | "cancel" | "first" }) => client.nexusTask(v.id, v.what), onSuccess: refresh, onError: failed });
  const checkAll = useMutation({
    mutationFn: () => client.nexusCheck([]),
    onSuccess: (t) => {
      setSaid({ text: `queued: ${t.title}`, bad: false });
      refresh();
    },
    onError: failed,
  });
  const clear = useMutation({
    mutationFn: async () => {
      for (const t of all.filter((t) => t.state === "done" || t.state === "cancelled")) await client.removeNexusTask(t.id);
    },
    onSuccess: refresh,
  });
  const button = (t: NexusTask, what: "pause" | "resume" | "cancel" | "first", label: string = what) => (
    <button className="small" onClick={() => control.mutate({ id: t.id, what })}>
      {label}
    </button>
  );
  return (
    <div className="games-page">
      <div className="games-head">
        <button onClick={onBack}>‹ Library</button>
        <h2 className="games-h">Downloads</h2>
        <button onClick={() => checkAll.mutate()} title="Check source URLs for all games">
          Check all for updates
        </button>
        <button onClick={() => clear.mutate()}>Clear finished</button>
      </div>
      {said && <p className={said.bad ? "error" : "muted"}>{said.text}</p>}
      <div className="games-downloads">
        <div className="card games-fields">
          <h3>Active</h3>
          {now.length === 0 && <p className="muted small-note">No active downloads or checks.</p>}
          {now.map((t) => (
            <div key={t.id} className="game-task">
              <div className="row">
                <span className="chip">{t.kind === "check" ? "Update check" : "Server download"}</span>
                <b>{t.title}</b>
                {button(t, "pause", "Pause")}
                {button(t, "cancel", "Cancel")}
              </div>
              <p className="muted small-note">
                {t.kind === "check"
                  ? `${t.done} / ${t.total} checked · ${t.message}`
                  : `${size(t.done)} / ${t.total > 0 ? size(t.total) : "?"} · ${size(t.speed)}/s · ${t.message}`}
              </p>
              {t.total > 0 && <progress className="games-progress" max={t.total} value={t.done} />}
            </div>
          ))}
        </div>
        <div className="card games-fields">
          <h3>Queued</h3>
          {next.length === 0 && <p className="muted small-note">Queue is empty.</p>}
          {next.map((t) => (
            <div key={t.id} className="game-task">
              <div className="row">
                <span className={t.state === "waiting" ? "chip active" : "chip"}>{t.state === "waiting" ? "Action needed" : t.state}</span>
                <b>{t.title}</b>
                {t.state === "queued" && button(t, "first", "Move to top")}
                {t.state === "queued" && button(t, "pause", "Pause")}
                {t.state === "paused" && button(t, "resume", "Resume")}
                {t.state === "waiting" && t.link && (
                  <button className="small" onClick={() => openTab(t.link!.url)}>
                    Open in browser
                  </button>
                )}
                {button(t, "cancel", "Cancel")}
              </div>
              {t.message && <p className="muted small-note">{t.message}</p>}
            </div>
          ))}
        </div>
        {done.length > 0 && (
          <div className="card games-fields">
            <h3>Completed</h3>
            {done
              .slice()
              .reverse()
              .slice(0, 40)
              .map((t) => (
                <div key={t.id} className="game-task">
                  <div className="row">
                    <b className={t.state === "failed" ? "error" : ""}>{t.title}</b>
                    {t.state === "failed" && button(t, "resume", "Retry")}
                  </div>
                  {t.message && <p className={t.state === "failed" ? "error small-note" : "muted small-note"}>{t.message}</p>}
                </div>
              ))}
          </div>
        )}
      </div>
    </div>
  );
}

/** Nexus's settings: where games, archives and pictures are kept on the server, and the rest. */
function Settings({ active, onStatus, onBack }: { active: boolean; onStatus: (s: string) => void; onBack: () => void }) {
  useEffect(() => {
    if (active) onStatus("Settings");
  }, [active, onStatus]);
  return (
    <div className="games-page">
      <div className="games-head">
        <button onClick={onBack}>‹ Library</button>
        <h2 className="games-h">Settings</h2>
      </div>
      <div className="games-downloads">
        <SettingsCard />
      </div>
    </div>
  );
}

function SettingsCard() {
  const client = useClient();
  const qc = useQueryClient();
  const kept = useQuery({ queryKey: ["nexus-settings"], queryFn: () => client.nexusSettings() });
  const [d, setD] = useState<NexusSettings | null>(null);
  // the server folder being chosen for one of the paths, and the folder shown in it
  const [browsing, setBrowsing] = useState<{ key: "library" | "archives" | "images"; label: string; start: string } | null>(null);
  const [browsingAt, setBrowsingAt] = useState("");
  useEffect(() => setBrowsingAt(""), [browsing]);
  useEffect(() => {
    if (kept.data) setD({ ...kept.data, itch_api_key: "", forget_itch_key: false });
  }, [kept.data]);
  const save = useMutation({
    mutationFn: (body: NexusSettings) => client.setNexusSettings(body),
    onSuccess: (s) => qc.setQueryData(["nexus-settings"], s),
  });
  if (!d) return <div className="card games-fields muted">Loading server settings…</div>;
  const set = <K extends keyof NexusSettings>(k: K, v: NexusSettings[K]) => setD({ ...d, [k]: v });
  return (
    <div className="card games-fields">
      <h3>Server</h3>
      <label className="row">
        <input type="checkbox" checked={!d.storage_off} onChange={(e) => set("storage_off", !e.target.checked)} /> Keep game files in storage on the server
      </label>
      <p className="muted small-note">
        {d.storage_off
          ? "Off: for when there is no server or NAS to keep games on. The desktop app installs games straight onto the PC from a folder or archive you pick, and uninstalling deletes them there, keeping only your save files. Press Save to apply."
          : "Games are kept in the game library on the server, and installed on a PC from there. Uninstalling keeps only your save files. Turn this off if there is no server or NAS to keep them on."}
      </p>
      <p className="muted small-note">
        Folders on the computer the Hyrust server runs on. Press Browse to choose one, or type its full path. Left empty, the default shown under it is used.
      </p>
      {(
        [
          ["library", "Game library", "The games' files, one folder each.", d.library_in_use],
          ["archives", "Archives", "Downloaded releases and your save files.", d.archives_in_use],
          ["images", "Cover images", "Covers, banners and screenshots; changed, the pictures kept move there.", d.images_in_use],
        ] as const
      )
        // with storage off, only the pictures' folder is still used
        .filter(([k]) => !d.storage_off || k === "images")
        .map(([k, label, said, inUse]) => (
        <div key={k}>
          <label className="games-label">
            {label}
            <span className="row path-row">
              <input value={d[k]} onChange={(e) => set(k, e.target.value)} placeholder={inUse} />
              <button type="button" onClick={() => setBrowsing({ key: k, label, start: d[k].trim() || inUse })}>
                Browse…
              </button>
            </span>
          </label>
          <p className="muted small-note">
            {said} In use: {inUse}
          </p>
        </div>
      ))}
      {browsing && (
        <div className="modal" role="presentation" onMouseDown={(e) => e.target === e.currentTarget && setBrowsing(null)}>
          <div className="dialog" role="dialog" aria-label={"Choose the " + browsing.label.toLowerCase() + " folder"}>
            <div className="dialog-head">
              <strong>Choose the {browsing.label.toLowerCase()} folder</strong>
            </div>
            <p className="muted small-note">Folders on the computer the Hyrust server runs on.</p>
            <FolderPicker picked={browsing.start} want="folder" onPick={(path) => setBrowsingAt(path)} />
            <div className="dialog-actions">
              <button
                className="primary"
                disabled={!browsingAt}
                onClick={() => {
                  set(browsing.key, browsingAt);
                  setBrowsing(null);
                }}
              >
                Use this folder
              </button>
              <button onClick={() => setBrowsing(null)}>Cancel</button>
            </div>
          </div>
        </div>
      )}
      <label className="games-label">
        Check for updates every (hours, 0: only when asked)
        <input type="number" min={0} max={720} value={d.check_every_hours} onChange={(e) => set("check_every_hours", Math.max(0, Number(e.target.value) || 0))} />
      </label>
      <label className="games-label">
        {d.itch_key_saved ? "itch.io API key (saved; enter a new key to replace)" : "itch.io API key"}
        <input type="password" autoComplete="off" value={d.itch_api_key} onChange={(e) => set("itch_api_key", e.target.value)} />
      </label>
      {d.itch_key_saved && (
        <label className="row">
          <input type="checkbox" checked={d.forget_itch_key} onChange={(e) => set("forget_itch_key", e.target.checked)} /> Clear saved itch.io API key
        </label>
      )}
      <label className="games-label">
        Ollama URL (reserved)
        <input value={d.ollama} onChange={(e) => set("ollama", e.target.value)} placeholder="http://localhost:11434" />
      </label>
      <label className="games-label">
        Ollama model (reserved)
        <input value={d.ollama_model} onChange={(e) => set("ollama_model", e.target.value)} />
      </label>
      {save.error && <p className="error">{String((save.error as Error).message)}</p>}
      {save.isSuccess && !save.isPending && <p className="muted small-note">Saved</p>}
      <div className="row">
        <button className="primary" disabled={save.isPending} onClick={() => save.mutate(d)}>
          Save
        </button>
      </div>
    </div>
  );
}
