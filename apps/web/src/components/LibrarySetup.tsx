import { useEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import type { FolderListing } from "../api/bindings/FolderListing";
import type { HydrusCheck } from "../api/bindings/HydrusCheck";
import type { SetupStatus } from "../api/bindings/SetupStatus";
import type { SetupTask } from "../api/bindings/SetupTask";
import { useClient } from "../api/context";

/// What the library dialog opens on.
export type SetupStep = "welcome" | "import" | "open";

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
  // The daemon came back on another library: start the app afresh there.
  const first = useRef<string | null>(null);
  useEffect(() => {
    if (!q.data) return;
    if (first.current === null) first.current = q.data.root;
    else if (q.data.root !== first.current) window.location.reload();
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
          not open until it is back.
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
  } else {
    body = (
      <>
        <p className="muted">
          {status.needs_welcome ? "This library is new and empty. How would you like to start?" : "Where should Hyrust's library be?"}
        </p>
        <div className="setup-choices">
          <button className="setup-choice" onClick={() => onStep("import")}>
            <strong>Import from Hydrus</strong>
            <span>Bring in a Hydrus database, tags and all. Its files stay where they are, on another drive too.</span>
          </button>
          <button className="setup-choice" onClick={() => onStep("open")}>
            <strong>Open another library</strong>
            <span>Use a Hyrust library in another folder or on an external drive, or make a new one there.</span>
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
    <div className="modal" onMouseDown={(e) => !busy && e.target === e.currentTarget && onClose()}>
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
  const [understood, setUnderstood] = useState(false);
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
        Close Hydrus first. Then find the folder that holds <code>client.db</code> (Hydrus's <code>db</code> folder). Folders marked{" "}
        <span className="folder-tag hydrus">Hydrus</span> are ones.
      </p>
      <FolderPicker onPick={setFolder} picked={folder} want="hydrus" compact={!!check && !check.problem} />
      {check && (
        <div className="setup-check">
          {check.problem ? (
            <p className="error">{check.problem}</p>
          ) : (
            <>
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
                    <span className="muted">Everything stays together on that drive and works on any computer it is plugged into.</span>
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
              <label className="setup-understood">
                <input type="checkbox" checked={understood} onChange={(e) => setUnderstood(e.target.checked)} />
                <span>
                  I understand Hyrust and Hydrus will share the same files. After switching, manage files in Hyrust only: deleting a file in Hydrus would
                  remove it from Hyrust too. Hydrus's database itself is only read, never changed.
                </span>
              </label>
            </>
          )}
        </div>
      )}
      <div className="dialog-actions">
        <button onClick={onBack}>back</button>
        <span className="spacer" />
        <button className="primary" disabled={!check || !!check.problem || !understood || starting} onClick={start}>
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

/// Browse the daemon's folders. A click opens a folder; the folder shown is
/// the one picked.
function FolderPicker({
  picked,
  onPick,
  want,
  compact = false,
}: {
  picked: string;
  onPick: (path: string, kind: FolderListing["kind"]) => void;
  want: "hydrus" | "hyrust";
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
              {f.kind !== "folder" && <span className={"folder-tag " + f.kind}>{f.kind === "hydrus" ? "Hydrus" : "Hyrust"}</span>}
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
            <span className="spinner" aria-hidden /> Importing into <code>{task.root}</code>… This can take a while for a big library; keep this window open.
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
                Imported. {task.report.every((l) => l.hydrus === l.hyrust) ? "All counts match Hydrus." : "Some counts differ from Hydrus (see below)."}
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
        <button onClick={() => setStep("import")}>import from Hydrus…</button>
        <button onClick={() => setStep("open")}>open another library…</button>
      </div>
      {!s.desktop && <p className="muted small-note">After switching, restart hyrustd with the new library's folder as --root.</p>}
      {step && <LibraryDialog status={s} step={step} onStep={setStep} onClose={() => setStep(null)} />}
    </section>
  );
}
