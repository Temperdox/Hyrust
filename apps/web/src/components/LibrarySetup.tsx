import Select from "./Select";
import { useEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import type { BackupEntry } from "../api/bindings/BackupEntry";
import type { FolderListing } from "../api/bindings/FolderListing";
import type { RecoverScan } from "../api/bindings/RecoverScan";
import type { HydrusCheck } from "../api/bindings/HydrusCheck";
import type { SetupStatus } from "../api/bindings/SetupStatus";
import type { SetupTask } from "../api/bindings/SetupTask";
import { useClient } from "../api/context";

/// What the library dialog opens on.
export type SetupStep = "welcome" | "import" | "open" | "restore" | "files";

function size(bytes: number): string {
  if (bytes >= 1 << 30) return `${(bytes / (1 << 30)).toFixed(1)} GB`;
  if (bytes >= 1 << 20) return `${(bytes / (1 << 20)).toFixed(1)} MB`;
  return `${Math.max(1, Math.round(bytes / 1024))} KB`;
}

function when(ms: number): string {
  return new Date(ms).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
}

/// Where the library lives, for the owner: the welcome screen on a new,
/// empty library, a progress view while an import runs or the daemon
/// restarts on another library, and a warning when the files' drive is
/// missing. Others (no database permission) never see any of it.
export function useSetup() {
  const client = useClient();
  const q = useQuery({
    queryKey: ["setup"],
    queryFn: () => client.setup(),
    retry: false,
    // Fast while something is happening (an import, a restart), then now and again.
    refetchInterval: (q) => {
      const t = q.state.data?.task;
      return t && (t.state === "running" || (t.state === "done" && t.restarting)) ? 1000 : 60_000;
    },
  });
  // The daemon came back on another library, or with its files in another
  // folder: start the app afresh there.
  const first = useRef<string | null>(null);
  useEffect(() => {
    if (!q.data) return;
    const now = `${q.data.root}\n${q.data.files_root}`;
    if (first.current === null) first.current = now;
    else if (now !== first.current) window.location.reload();
  }, [q.data]);
  return q;
}

export function SetupGate() {
  const setup = useSetup();
  const [closed, setClosed] = useState(false);
  const [step, setStep] = useState<SetupStep | null>(null);
  const s = setup.data;
  if (!s) return null;
  const busy = s.task?.state === "running" || (s.task?.state === "done" && s.task.restarting);
  const open = step ?? (busy || (s.needs_welcome && !closed) ? "welcome" : null);
  return (
    <>
      {s.files_missing && (
        <div className="setup-banner" role="alert">
          The library's files folder is not there: <code>{s.files_root}</code>. If it is on an external drive, plug the drive in. Pictures and videos will
          not open until it is back.{" "}
          <button className="small" onClick={() => setStep("files")}>
            the files are somewhere else…
          </button>
        </div>
      )}
      {open && (
        <LibraryDialog
          status={s}
          step={open}
          onStep={setStep}
          onClose={() => {
            setStep(null);
            setClosed(true);
          }}
        />
      )}
    </>
  );
}

/// The library dialog: the welcome choices, importing from Hydrus, or
/// opening another library.
export function LibraryDialog({
  status,
  step,
  onStep,
  onClose,
}: {
  status: SetupStatus;
  step: SetupStep;
  onStep: (s: SetupStep) => void;
  onClose: () => void;
}) {
  const client = useClient();
  const setup = useSetup();
  const [error, setError] = useState<string | null>(null);
  // Show the task once one is started here (or one is still going); an
  // earlier one's outcome is not shown again.
  const [started, setStarted] = useState(false);
  // Kept once seen: the restarted daemon knows of no task, and the restart
  // view stays until the page reloads.
  const [seen, setSeen] = useState<SetupTask | null>(status.task);
  useEffect(() => {
    if (setup.data?.task) setSeen(setup.data.task);
  }, [setup.data]);
  const task = setup.data?.task ?? seen;
  const busy = task?.state === "running" || (task?.state === "done" && task.restarting);

  useEffect(() => {
    if (busy) return;
    function onKey(e: KeyboardEvent) {
      if (e.key === "Escape") onClose();
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [busy, onClose]);

  let body;
  if (task && (busy || started)) {
    body = <TaskView task={task} desktop={status.desktop} onBack={() => setStarted(false)} onClose={onClose} />;
  } else if (step === "import") {
    body = <ImportHydrus status={status} onBack={() => onStep("welcome")} onError={setError} onStarted={() => setStarted(true)} />;
  } else if (step === "open") {
    body = <OpenLibrary status={status} onBack={() => onStep("welcome")} onError={setError} onStarted={() => setStarted(true)} />;
  } else if (step === "restore") {
    body = <RestoreBackup status={status} onBack={() => onStep("welcome")} onError={setError} onStarted={() => setStarted(true)} />;
  } else if (step === "files") {
    body = <LocateFiles status={status} onBack={onClose} onError={setError} onStarted={() => setStarted(true)} />;
  } else {
    body = (
      <>
        <p className="muted">
          {status.needs_welcome ? "This library is new and empty. How would you like to start?" : "Where should Hyrust's library be?"}
        </p>
        <div className="setup-choices">
          <button className="setup-choice" onClick={() => onStep("import")}>
            <strong>Move over from Hydrus</strong>
            <span>Bring in a Hydrus database, tags, subscriptions and all. Hyrust takes over its files where they are, on another drive too.</span>
          </button>
          <button className="setup-choice" onClick={() => onStep("open")}>
            <strong>Open another library</strong>
            <span>Use a Hyrust library in another folder or on an external drive, or make a new one there.</span>
          </button>
          <button className="setup-choice" onClick={() => onStep("restore")}>
            <strong>Restore from a backup</strong>
            <span>Get a library back from a database backup Hyrust made, after losing a drive or the database.</span>
          </button>
          {status.needs_welcome && (
            <button
              className="setup-choice"
              onClick={() =>
                void client
                  .setupWelcomed()
                  .then(() => setup.refetch())
                  .then(onClose)
                  .catch((e: Error) => setError(e.message))
              }
            >
              <strong>Start fresh</strong>
              <span>Keep this empty library at {status.root} and add files yourself.</span>
            </button>
          )}
        </div>
      </>
    );
  }
  return (
    <div className="modal" role="presentation" onMouseDown={(e) => !busy && e.target === e.currentTarget && onClose()}>
      <div className="dialog setup-dialog" role="dialog" aria-label="library">
        <div className="dialog-head">
          <strong>{status.needs_welcome ? "Welcome to Hyrust" : "Library"}</strong>
          <span className="spacer" />
          {!busy && (
            <button className="small" onClick={onClose}>
              close
            </button>
          )}
        </div>
        {body}
        {error && <p className="error setup-error">{error}</p>}
      </div>
    </div>
  );
}

type StepProps = { status: SetupStatus; onBack: () => void; onError: (e: string | null) => void; onStarted: () => void };

function ImportHydrus({ status, onBack, onError, onStarted }: StepProps) {
  const client = useClient();
  const setup = useSetup();
  const [folder, setFolder] = useState("");
  const [check, setCheck] = useState<HydrusCheck | null>(null);
  const [place, setPlace] = useState<"beside" | "computer">("beside");
  const [starting, setStarting] = useState(false);

  useEffect(() => {
    setCheck(null);
    onError(null);
    if (!folder) return;
    let gone = false;
    client
      .checkHydrus(folder)
      .then((c) => !gone && setCheck(c))
      .catch((e: Error) => !gone && onError(e.message));
    return () => {
      gone = true;
    };
  }, [client, folder, onError]);

  const root = check ? (place === "beside" ? check.beside_root : status.local_root) : "";
  const start = () => {
    setStarting(true);
    onError(null);
    client
      .importHydrus(folder, root)
      .then(() => setup.refetch())
      .then(onStarted)
      .catch((e: Error) => onError(e.message))
      .finally(() => setStarting(false));
  };

  return (
    <>
      <p className="muted">
        Close Hydrus first, for good: Hyrust takes its place. Then find the folder that holds <code>client.db</code> (Hydrus's <code>db</code> folder). Folders marked{" "}
        <span className="folder-tag hydrus">Hydrus</span> are ones.
      </p>
      <FolderPicker onPick={setFolder} picked={folder} want="hydrus" compact={!!check && !check.problem} />
      {check && (
        <div className="setup-check">
          {check.problem ? (
            <p className="error">{check.problem}</p>
          ) : (
            <>
              {check.warning && <p className="setup-note">{check.warning}</p>}
              <p>
                <strong>{check.files.toLocaleString()}</strong> files in this Hydrus database. Its files are in <code>{check.files_dir}</code>
                {check.thumbs_dir !== check.files_dir && (
                  <>
                    {" "}
                    and its thumbnails in <code>{check.thumbs_dir}</code>
                  </>
                )}
                ; Hyrust uses them where they are, nothing is copied.
              </p>
              <fieldset className="setup-place">
                <legend>Where should Hyrust keep its library (tags, search index, settings)?</legend>
                <label>
                  <input type="radio" checked={place === "beside"} onChange={() => setPlace("beside")} />
                  <span>
                    <strong>Beside the Hydrus database</strong> <code>{check.beside_root}</code>
                    <br />
                    <span className="muted">Everything stays together on that drive, and keeps working when the drive's letter changes or it is plugged into another computer.</span>
                  </span>
                </label>
                <label>
                  <input type="radio" checked={place === "computer"} onChange={() => setPlace("computer")} />
                  <span>
                    <strong>On this computer</strong> <code>{status.local_root}</code>
                    <br />
                    <span className="muted">Faster on a slow drive; the drive still has to be plugged in for pictures and videos.</span>
                  </span>
                </label>
              </fieldset>
              <p className="setup-note">
                After importing, Hyrust uses <code>{check.files_dir}</code> as its own files folder: keep it, even when you uninstall Hydrus. Do not
                run Hydrus on it again, as the two would not know of each other's changes. Subscriptions carry on in Hyrust as they were (paused ones
                stay paused). Hydrus's database is only read and left as it was, so it stays a copy of your library as it is today.
              </p>
            </>
          )}
        </div>
      )}
      <div className="dialog-actions">
        <button onClick={onBack}>back</button>
        <span className="spacer" />
        <button className="primary" disabled={!check || !!check.problem || starting} onClick={start}>
          {starting ? "starting…" : "import"}
        </button>
      </div>
    </>
  );
}

function OpenLibrary({ status, onBack, onError, onStarted }: StepProps) {
  const client = useClient();
  const setup = useSetup();
  const [folder, setFolder] = useState("");
  const [kind, setKind] = useState<FolderListing["kind"] | null>(null);
  const [starting, setStarting] = useState(false);
  const current = folder === status.root;
  return (
    <>
      <p className="muted">
        Choose a folder holding a Hyrust library (marked <span className="folder-tag hyrust">Hyrust</span>), or an empty folder for a new library.
      </p>
      <FolderPicker
        onPick={(p, k) => {
          setFolder(p);
          setKind(k);
          onError(null);
        }}
        picked={folder}
        want="hyrust"
      />
      {folder && (
        <p className="muted">
          {current
            ? "This is the library in use."
            : kind === "hyrust"
              ? `Hyrust will restart on the library in ${folder}.`
              : kind === "hydrus"
                ? "That is a Hydrus database: go back and choose Import from Hydrus."
                : `A new, empty library will be made in ${folder}.`}
        </p>
      )}
      <div className="dialog-actions">
        <button onClick={onBack}>back</button>
        <span className="spacer" />
        <button
          className="primary"
          disabled={!folder || current || kind === "hydrus" || starting}
          onClick={() => {
            setStarting(true);
            client
              .openLibrary(folder)
              .then(() => setup.refetch())
              .then(onStarted)
              .catch((e: Error) => onError(e.message))
              .finally(() => setStarting(false));
          }}
        >
          {kind === "hyrust" ? "open" : "make library here"}
        </button>
      </div>
    </>
  );
}

/// Choose a backup and the folder for the library made from it.
function RestoreBackup({ status, onBack, onError, onStarted }: StepProps) {
  const client = useClient();
  const setup = useSetup();
  const [folder, setFolder] = useState("");
  const [backups, setBackups] = useState<BackupEntry[]>([]);
  const [chosen, setChosen] = useState("");
  const [root, setRoot] = useState(status.root + "-restored");
  const [starting, setStarting] = useState(false);

  useEffect(() => {
    setBackups([]);
    setChosen("");
    if (!folder) return;
    let gone = false;
    client
      .backupsIn(folder)
      .then((b) => {
        if (gone) return;
        setBackups(b);
        setChosen(b[0]?.path ?? "");
      })
      .catch((e: Error) => !gone && onError(e.message));
    return () => {
      gone = true;
    };
  }, [client, folder, onError]);

  return (
    <>
      <p className="muted">
        Find the folder Hyrust keeps its database backups in (marked <span className="folder-tag backup">backups</span>). The backup holds the tags, urls
        and everything else Hyrust knows; the pictures and videos themselves are used where they were, when they are still there.
      </p>
      <FolderPicker
        onPick={(p) => {
          setFolder(p);
          onError(null);
        }}
        picked={folder}
        want="backup"
        compact={backups.length > 0}
      />
      {folder && backups.length === 0 && <p className="muted">No backups in this folder.</p>}
      {backups.length > 0 && (
        <div className="setup-check">
          <label className="setup-field">
            <span>backup</span>
            <Select value={chosen} onChange={(e) => setChosen(e.target.value)}>
              {backups.map((b) => (
                <option key={b.path} value={b.path}>
                  {when(b.created_ms)} ({size(b.size)})
                </option>
              ))}
            </Select>
          </label>
          <label className="setup-field">
            <span>new library folder</span>
            <input value={root} onChange={(e) => setRoot(e.target.value)} spellCheck={false} />
          </label>
          <p className="setup-note">
            A backup is never restored over a library: it goes into a new folder, and the library in use now is left as it is. Afterwards, Settings &gt;
            library can find files that are missing and download them again.
          </p>
        </div>
      )}
      <div className="dialog-actions">
        <button onClick={onBack}>back</button>
        <span className="spacer" />
        <button
          className="primary"
          disabled={!chosen || !root.trim() || starting}
          onClick={() => {
            setStarting(true);
            onError(null);
            client
              .restoreBackup(chosen, root.trim())
              .then(() => setup.refetch())
              .then(onStarted)
              .catch((e: Error) => onError(e.message))
              .finally(() => setStarting(false));
          }}
        >
          {starting ? "restoring…" : "restore"}
        </button>
      </div>
    </>
  );
}

/// Point the library at the folder its files are in now.
function LocateFiles({ status, onBack, onError, onStarted }: StepProps) {
  const client = useClient();
  const setup = useSetup();
  const [folder, setFolder] = useState("");
  const [starting, setStarting] = useState(false);
  return (
    <>
      <p className="muted">
        The library looks for its files in <code>{status.files_root}</code>. If they were moved, choose the folder that holds <code>f00</code> to{" "}
        <code>fff</code> now. If they are lost, choose an empty folder: Hyrust can then download again the files it has urls for.
      </p>
      <FolderPicker
        onPick={(p) => {
          setFolder(p);
          onError(null);
        }}
        picked={folder}
        want="folder"
      />
      <div className="dialog-actions">
        <button onClick={onBack}>cancel</button>
        <span className="spacer" />
        <button
          className="primary"
          disabled={!folder || folder === status.files_root || starting}
          onClick={() => {
            setStarting(true);
            onError(null);
            client
              .setFilesLocation(folder)
              .then(() => setup.refetch())
              .then(onStarted)
              .catch((e: Error) => onError(e.message))
              .finally(() => setStarting(false));
          }}
        >
          use this folder
        </button>
      </div>
    </>
  );
}

/// Browse the daemon's folders. A click opens a folder; the folder shown is
/// the one picked.
export function FolderPicker({
  picked,
  onPick,
  want,
  compact = false,
}: {
  picked: string;
  onPick: (path: string, kind: FolderListing["kind"]) => void;
  want: "hydrus" | "hyrust" | "backup" | "folder";
  /** Smaller once the folder is found, to leave room for what follows. */
  compact?: boolean;
}) {
  const client = useClient();
  const [path, setPath] = useState(picked);
  const [typed, setTyped] = useState(picked);
  const listing = useQuery({ queryKey: ["folders", path], queryFn: () => client.folders(path), retry: false });
  const l = listing.data;

  useEffect(() => {
    setTyped(path);
    if (l && l.path === path && path) onPick(l.path, l.kind);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [l, path]);

  return (
    <div className="folder-picker">
      <form
        className="folder-path"
        onSubmit={(e) => {
          e.preventDefault();
          setPath(typed.trim());
        }}
      >
        <button type="button" className="small" disabled={!l || l.parent === null} onClick={() => l && l.parent !== null && setPath(l.parent)} title="up one folder">
          up
        </button>
        <input value={typed} onChange={(e) => setTyped(e.target.value)} placeholder="drives" spellCheck={false} aria-label="folder" />
        <button type="submit" className="small">
          go
        </button>
      </form>
      <ul className={"folder-list" + (compact ? " compact" : "")} aria-label="folders">
        {listing.isError && <li className="error">{(listing.error as Error).message}</li>}
        {l && l.folders.length === 0 && <li className="muted">no folders here</li>}
        {l?.folders.map((f) => (
          <li key={f.path}>
            <button className={"folder" + (f.kind === want ? " wanted" : "")} onClick={() => setPath(f.path)}>
              <span className="folder-name">{f.name}</span>
              {f.kind !== "folder" && <span className={"folder-tag " + f.kind}>{f.kind === "hydrus" ? "Hydrus" : f.kind === "hyrust" ? "Hyrust" : "backups"}</span>}
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}

/// An import's progress and outcome. After a switch the daemon restarts on
/// the new library, and `useSetup` reloads the page when it is back.
function TaskView({ task, desktop, onBack, onClose }: { task: SetupTask; desktop: boolean; onBack: () => void; onClose: () => void }) {
  const last = task.log[task.log.length - 1];
  return (
    <div className="setup-task">
      {task.state === "running" && (
        <>
          <p>
            <span className="spinner" aria-hidden /> Working on <code>{task.root}</code>… This can take a while for a big library; keep this window open.
          </p>
          {last && <p className="muted mono">{last}</p>}
        </>
      )}
      {task.state === "failed" && (
        <>
          <p className="error">It did not work: {task.error}</p>
          <div className="dialog-actions">
            <span className="spacer" />
            <button onClick={onBack}>try again</button>
          </div>
        </>
      )}
      {task.state === "done" && (
        <>
          {task.report.length > 0 && (
            <details open={task.report.some((l) => l.hydrus !== l.hyrust)}>
              <summary>
                Done. {task.report.every((l) => l.hydrus === l.hyrust) ? "All counts match Hydrus." : "Some counts differ from Hydrus (see below)."}
              </summary>
              <table className="setup-report">
                <thead>
                  <tr>
                    <th>what</th>
                    <th>Hydrus</th>
                    <th>Hyrust</th>
                  </tr>
                </thead>
                <tbody>
                  {task.report.map((l) => (
                    <tr key={l.what} className={l.hydrus === l.hyrust ? "" : "differs"}>
                      <td>{l.what}</td>
                      <td>{l.hydrus.toLocaleString()}</td>
                      <td>{l.hyrust.toLocaleString()}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
              {task.notes.map((n) => (
                <p key={n} className="muted small-note">
                  {n}
                </p>
              ))}
            </details>
          )}
          {task.restarting ? (
            <p>
              <span className="spinner" aria-hidden /> Hyrust is restarting on <code>{task.root}</code>…
            </p>
          ) : (
            <>
              <p>
                {desktop ? "Done." : "Done. Restart hyrustd on the new library to use it:"} {!desktop && <code>hyrustd --root "{task.root}"</code>}
              </p>
              <div className="dialog-actions">
                <span className="spacer" />
                <button onClick={onClose}>close</button>
              </div>
            </>
          )}
        </>
      )}
    </div>
  );
}

/// Settings > Library: where it is, and the ways to change it.
export function LibraryCard() {
  const setup = useSetup();
  const [step, setStep] = useState<SetupStep | null>(null);
  const s = setup.data;
  if (setup.isError || !s) return null;
  return (
    <section className="card">
      <div className="card-head">
        <h3>library</h3>
      </div>
      <dl className="setup-where">
        <dt>library</dt>
        <dd>
          <code>{s.root}</code>
        </dd>
        <dt>files</dt>
        <dd>
          <code>{s.files_root}</code> {s.files_missing && <span className="error">not found</span>}
        </dd>
        {s.thumbs_root !== s.files_root && (
          <>
            <dt>thumbnails</dt>
            <dd>
              <code>{s.thumbs_root}</code>
            </dd>
          </>
        )}
      </dl>
      <div className="dialog-actions">
        <button onClick={() => setStep("import")}>move over from Hydrus…</button>
        <button onClick={() => setStep("open")}>open another library…</button>
        <button onClick={() => setStep("restore")}>restore from a backup…</button>
        <button onClick={() => setStep("files")}>files are in another folder…</button>
      </div>
      {!s.desktop && <p className="muted small-note">After switching, restart hyrustd with the new library's folder as --root.</p>}
      {step && <LibraryDialog status={s} step={step} onStep={setStep} onClose={() => setStep(null)} />}
      <BackupSettings />
      <Repair filesMissing={s.files_missing} />
    </section>
  );
}

/// Settings > library > backups: where the database is copied to, how
/// often, how many are kept.
function BackupSettings() {
  const client = useClient();
  const q = useQuery({ queryKey: ["backup"], queryFn: () => client.backupStatus(), retry: false, refetchInterval: 60_000 });
  const [dir, setDir] = useState<string | null>(null);
  const [every, setEvery] = useState<number | null>(null);
  const [keep, setKeep] = useState<number | null>(null);
  const [picking, setPicking] = useState(false);
  const [busy, setBusy] = useState<"" | "save" | "run">("");
  const [error, setError] = useState<string | null>(null);
  const b = q.data;
  if (q.isError || !b) return null;
  const d = dir ?? b.dir ?? "";
  const e = every ?? b.every_hours;
  const k = keep ?? b.keep;
  const changed = d !== (b.dir ?? "") || e !== b.every_hours || k !== b.keep;
  const act = (what: "save" | "run", call: () => Promise<unknown>) => {
    setBusy(what);
    setError(null);
    call()
      .then(() => {
        setDir(null);
        setEvery(null);
        setKeep(null);
        return q.refetch();
      })
      .catch((err: Error) => setError(err.message))
      .finally(() => setBusy(""));
  };
  return (
    <div className="setup-sub">
      <h4>database backups</h4>
      <p className="muted small-note">
        Copies of the database (tags, urls, ratings, subscriptions: everything but the pictures and videos themselves), kept in a folder of your choice.
        Put it on another drive than the library. With a backup, a lost database is restored, and lost files are downloaded again from their urls.
      </p>
      <label className="setup-field">
        <span>backup folder</span>
        <input value={d} onChange={(ev) => setDir(ev.target.value)} placeholder="none: backups are off" spellCheck={false} aria-label="backup folder" />
        <button className="small" onClick={() => setPicking(!picking)}>
          {picking ? "done" : "browse…"}
        </button>
      </label>
      {picking && <FolderPicker picked={d} onPick={(p) => setDir(p)} want="backup" compact />}
      <div className="setup-row">
        <label className="setup-field">
          <span>back up every</span>
          <input type="number" min={0} value={e} onChange={(ev) => setEvery(Math.max(0, Number(ev.target.value) || 0))} aria-label="hours between backups" />
          <span>hours{e === 0 ? " (only by hand)" : ""}</span>
        </label>
        <label className="setup-field">
          <span>keep the newest</span>
          <input type="number" min={1} value={k} onChange={(ev) => setKeep(Math.max(1, Number(ev.target.value) || 1))} aria-label="backups kept" />
        </label>
      </div>
      {b.dir_missing && <p className="error">The backup folder is not there. If it is on an external drive, plug the drive in.</p>}
      {b.last_error && <p className="error">The last backup failed: {b.last_error}</p>}
      {error && <p className="error">{error}</p>}
      <div className="dialog-actions">
        <button className="primary" disabled={!changed || busy !== ""} onClick={() => act("save", () => client.saveBackupSettings({ dir: d.trim() || null, every_hours: e, keep: k }))}>
          save
        </button>
        <button disabled={!b.dir || changed || busy !== "" || b.running} onClick={() => act("run", () => client.runBackup())}>
          {busy === "run" || b.running ? "backing up…" : "back up now"}
        </button>
        <span className="muted small-note">the database is {size(b.database_size)}</span>
      </div>
      {b.backups.length > 0 && (
        <ul className="backup-list" aria-label="backups">
          {b.backups.map((x) => (
            <li key={x.path}>
              <span>{when(x.created_ms)}</span> <span className="muted">{size(x.size)}</span>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

/// Settings > library > repair: the database against the files folder.
function Repair({ filesMissing }: { filesMissing: boolean }) {
  const client = useClient();
  const [scan, setScan] = useState<RecoverScan | null>(null);
  const [busy, setBusy] = useState(false);
  const [said, setSaid] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const run = (call: () => Promise<string | null>) => {
    setBusy(true);
    setError(null);
    call()
      .then(setSaid)
      .catch((e: Error) => setError(e.message))
      .finally(() => setBusy(false));
  };
  const lost = scan ? scan.missing - scan.missing_with_urls : 0;
  return (
    <div className="setup-sub">
      <h4>repair</h4>
      <p className="muted small-note">
        Check that every file the library knows is on disk, and that every file on disk is in the library. Lost files are downloaded again from the urls
        recorded for them, at the sites' usual pace; only a download that is exactly the lost file is kept.
      </p>
      <div className="dialog-actions">
        <button
          disabled={busy || filesMissing}
          onClick={() =>
            run(() =>
              client.recoverScan().then((s) => {
                setScan(s);
                return null;
              }),
            )
          }
        >
          {busy ? "working…" : "check files"}
        </button>
        {filesMissing && <span className="muted small-note">the files folder has to be there first</span>}
      </div>
      {scan && (
        <div className="setup-check">
          <p>
            {scan.checked.toLocaleString()} files checked: <strong>{scan.missing.toLocaleString()}</strong> missing from disk,{" "}
            <strong>{scan.unknown.toLocaleString()}</strong> on disk the library does not know.
          </p>
          {scan.missing > 0 && (
            <p>
              {scan.missing_with_urls.toLocaleString()} of the missing files have a url to download them from again
              {lost > 0 && `; ${lost.toLocaleString()} have none and can only come back from a copy of the file`}.
            </p>
          )}
          <div className="dialog-actions">
            {scan.missing_with_urls > 0 && (
              <button
                className="primary"
                disabled={busy}
                onClick={() => run(() => client.recoverMissing().then((j) => `Queued: ${j.name}. It runs with the other downloads; its progress is under downloads.`))}
              >
                download {scan.missing_with_urls.toLocaleString()} lost files again
              </button>
            )}
            {scan.unknown > 0 && (
              <button disabled={busy} onClick={() => run(() => client.recoverUnknown().then((j) => `Queued: ${j.name}. They arrive in the inbox.`))}>
                bring in {scan.unknown.toLocaleString()} files found on disk
              </button>
            )}
          </div>
        </div>
      )}
      {said && <p className="muted">{said}</p>}
      {error && <p className="error">{error}</p>}
    </div>
  );
}
