import { Children, isValidElement, useEffect, useId, useLayoutEffect, useRef, useState, type ChangeEvent, type KeyboardEvent, type ReactNode } from "react";
import { createPortal } from "react-dom";

interface Option {
  value: string;
  label: string;
  disabled: boolean;
  title?: string;
}

function textOf(node: ReactNode): string {
  if (node == null || typeof node === "boolean") return "";
  if (typeof node === "string" || typeof node === "number") return String(node);
  if (Array.isArray(node)) return node.map(textOf).join("");
  if (isValidElement<{ children?: ReactNode }>(node)) return textOf(node.props.children);
  return "";
}

/// The `<option>`s among the children, through arrays and fragments.
function optionsOf(children: ReactNode, out: Option[] = []): Option[] {
  Children.forEach(children, (c) => {
    if (!isValidElement<{ value?: string | number; disabled?: boolean; title?: string; children?: ReactNode }>(c)) return;
    if (c.type === "option") {
      const label = textOf(c.props.children);
      out.push({ value: String(c.props.value ?? label), label, disabled: !!c.props.disabled, title: c.props.title });
    } else {
      optionsOf(c.props.children, out);
    }
  });
  return out;
}

interface Props {
  value: string | number;
  /// As a `<Select>`'s: only `e.target.value` is there to read.
  onChange: (e: ChangeEvent<HTMLSelectElement>) => void;
  children: ReactNode;
  className?: string;
  id?: string;
  title?: string;
  disabled?: boolean;
}

/// A dropdown drawn by the app, so its list has the app's look in every
/// browser. Takes `<option>` children, `value` and `onChange` as a
/// `<Select>` does. Keys as the native one: arrows, home and end, enter or
/// space to choose, escape to close, and typing jumps to an option.
export default function Select({ value, onChange, children, className, id, title, disabled }: Props) {
  const options = optionsOf(children);
  const current = options.findIndex((o) => o.value === String(value));
  const [open, setOpen] = useState(false);
  const listId = useId();
  const [at, setAt] = useState(current);
  const [box, setBox] = useState<{ left: number; top?: number; bottom?: number; width: number; max: number } | null>(null);
  const button = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLUListElement>(null);
  const typed = useRef({ text: "", at: 0 });
  const pointer = useRef<{ x: number; y: number } | null>(null);

  const place = () => {
    const r = button.current?.getBoundingClientRect();
    if (!r) return;
    const below = innerHeight - r.bottom - 12;
    const above = r.top - 12;
    const need = Math.min(360, options.length * 32 + 14);
    const up = below < need && above > below;
    setBox({
      left: Math.max(8, Math.min(r.left, innerWidth - r.width - 8)),
      width: r.width,
      max: Math.max(120, Math.min(360, up ? above : below)),
      ...(up ? { bottom: innerHeight - r.top + 4 } : { top: r.bottom + 4 }),
    });
  };
  const show = () => {
    if (disabled || options.length === 0) return;
    place();
    pointer.current = null;
    setAt(current >= 0 ? current : options.findIndex((o) => !o.disabled));
    setOpen(true);
  };
  const close = (focus = true) => {
    setOpen(false);
    if (focus) button.current?.focus();
  };
  const choose = (i: number) => {
    const o = options[i];
    if (!o || o.disabled) return;
    close();
    if (o.value !== String(value)) onChange({ target: { value: o.value } } as ChangeEvent<HTMLSelectElement>);
  };
  const step = (from: number, by: number) => {
    for (let i = from + by; i >= 0 && i < options.length; i += by) if (!options[i].disabled) return i;
    return from;
  };

  useLayoutEffect(() => {
    if (open) list.current?.querySelector(".select-option.at")?.scrollIntoView({ block: "nearest" });
  }, [open, at]);
  useEffect(() => {
    if (!open) return;
    const away = (e: Event) => {
      const t = e.target as Node;
      if (!button.current?.contains(t) && !list.current?.contains(t)) close(false);
    };
    const moved = (e: Event) => {
      if (e.type === "resize" || !list.current?.contains(e.target as Node)) close(false);
    };
    document.addEventListener("mousedown", away, true);
    window.addEventListener("scroll", moved, true);
    window.addEventListener("resize", moved);
    return () => {
      document.removeEventListener("mousedown", away, true);
      window.removeEventListener("scroll", moved, true);
      window.removeEventListener("resize", moved);
    };
  }, [open]);

  const onKey = (e: KeyboardEvent) => {
    const k = e.key;
    if (!open) {
      if (k === "ArrowDown" || k === "ArrowUp" || k === "Enter" || k === " ") {
        e.preventDefault();
        show();
      }
      return;
    }
    if (k === "Escape" || k === "Tab") {
      if (k === "Escape") {
        e.preventDefault();
        e.stopPropagation();
      }
      close();
    } else if (k === "ArrowDown" || k === "ArrowUp") {
      e.preventDefault();
      setAt((i) => step(i, k === "ArrowDown" ? 1 : -1));
    } else if (k === "Home" || k === "End") {
      e.preventDefault();
      setAt(k === "Home" ? step(-1, 1) : step(options.length, -1));
    } else if (k === "Enter" || k === " ") {
      e.preventDefault();
      choose(at);
    } else if (k.length === 1) {
      const now = Date.now();
      const t = typed.current;
      t.text = (now - t.at < 700 ? t.text : "") + k.toLowerCase();
      t.at = now;
      const hit = options.findIndex((o) => !o.disabled && o.label.toLowerCase().startsWith(t.text));
      if (hit >= 0) setAt(hit);
    }
  };

  return (
    <>
      <button
        type="button"
        ref={button}
        id={id}
        title={title}
        disabled={disabled}
        className={"select" + (open ? " open" : "") + (className ? " " + className : "")}
        role="combobox"
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={open ? listId : undefined}
        onClick={() => (open ? close() : show())}
        onKeyDown={onKey}
      >
        <span className="select-value">
          <span className="select-label">{current >= 0 ? options[current].label : ""}</span>
          {/* every label, unseen: the button is as wide as its widest option */}
          {options.map((o, i) => (
            <span key={i} className="select-sizer" aria-hidden>
              {o.label}
            </span>
          ))}
        </span>
      </button>
      {open &&
        box &&
        createPortal(
          <ul
            ref={list}
            id={listId}
            className="select-list"
            role="listbox"
            style={{ left: box.left, top: box.top, bottom: box.bottom, minWidth: box.width, maxHeight: box.max }}
          >
            {options.map((o, i) => (
              <li
                key={i}
                role="option"
                aria-selected={i === current}
                aria-disabled={o.disabled}
                title={o.title}
                className={"select-option" + (i === at ? " at" : "") + (i === current ? " current" : "") + (o.disabled ? " disabled" : "")}
                onMouseMove={(e) => {
                  // only a pointer that moved: one resting where the list opens does not take the highlight
                  const was = pointer.current;
                  pointer.current = { x: e.clientX, y: e.clientY };
                  if (was && (was.x !== e.clientX || was.y !== e.clientY) && !o.disabled) setAt(i);
                }}
                onMouseDown={(e) => e.preventDefault()}
                onClick={() => choose(i)}
              >
                {o.label}
              </li>
            ))}
          </ul>,
          document.body,
        )}
    </>
  );
}
