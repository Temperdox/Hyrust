import { Component, lazy, type ComponentType, type ReactNode } from "react";

/// When the page last reloaded itself to fetch a newer build.
const RELOADED = "hyrust.reloadedForBuild";

/// A page that is fetched when first opened. The files of a build have
/// names of their own, so a tab left open across an update asks for a file
/// the server no longer has. The fetch is tried twice; if it still fails the
/// tab reloads once to pick up the new build, and only if that did not help
/// is the failure shown (by the boundary below).
export function lazyPage<T extends ComponentType<any>>(load: () => Promise<{ default: T }>) {
  return lazy(async () => {
    try {
      return await load();
    } catch {
      try {
        return await load();
      } catch (e) {
        const last = Number(sessionStorage.getItem(RELOADED) ?? 0);
        if (Date.now() - last > 60_000) {
          sessionStorage.setItem(RELOADED, String(Date.now()));
          location.reload();
          // nothing more to show: the tab is on its way out
          return new Promise<{ default: T }>(() => {});
        }
        throw e;
      }
    }
  });
}

/// Keeps a page that fails from taking the whole app with it: the failure is
/// said where the page would be, with a button that loads the app again, and everything
/// around it carries on.
export class PageBoundary extends Component<{ children: ReactNode }, { error: Error | null }> {
  state = { error: null as Error | null };

  static getDerivedStateFromError(error: Error) {
    return { error };
  }

  componentDidCatch(error: Error) {
    console.error("a page failed", error);
  }

  render() {
    const { error } = this.state;
    if (!error) return this.props.children;
    return (
      <div className="page-failed" role="alert">
        <section className="card">
          <h3>this page could not be shown</h3>
          <p className="muted">
            Usually the app was updated while this tab was open. Loading it again fetches the new one; nothing in the library is affected.
          </p>
          <p className="page-failed-why">{error.message}</p>
          <div className="page-failed-acts">
            <button className="primary" onClick={() => location.reload()}>
              load again
            </button>
          </div>
        </section>
      </div>
    );
  }
}
