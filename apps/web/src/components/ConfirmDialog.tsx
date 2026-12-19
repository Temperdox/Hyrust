import { useEffect, type ReactNode } from "react";

/// A small modal question in the middle of the screen with a dangerous
/// confirm button. Escape cancels; Enter presses whichever button has
/// focus, which is cancel unless `focus` says otherwise.
export default function ConfirmDialog({
  title,
  body,
  confirmLabel,
  cancelLabel = "cancel",
  focus = "cancel",
  pending = false,
  onConfirm,
  onCancel,
  children,
}: {
  title: string;
  body: string;
  confirmLabel: string;
  cancelLabel?: string;
  focus?: "cancel" | "confirm";
  pending?: boolean;
  onConfirm: () => void;
  onCancel: () => void;
  /// Shown under the body: a choice that goes with the question.
  children?: ReactNode;
}) {
  useEffect(() => {
    function onKey(e: KeyboardEvent) {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        onCancel();
      }
    }
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [onCancel]);
  return (
    <div className="modal" role="presentation" onMouseDown={(e) => e.target === e.currentTarget && onCancel()}>
      <div className="dialog confirm-dialog" role="alertdialog" aria-label={title}>
        <div className="dialog-head">
          <strong>{title}</strong>
        </div>
        <p className="muted">{body}</p>
        {children}
        <div className="dialog-actions">
          <span className="spacer" />
          <button onClick={onCancel} disabled={pending} autoFocus={focus === "cancel"}>
            {cancelLabel}
          </button>
          <button className="danger" onClick={onConfirm} disabled={pending} autoFocus={focus === "confirm"}>
            {pending ? "working…" : confirmLabel}
          </button>
        </div>
      </div>
    </div>
  );
}
