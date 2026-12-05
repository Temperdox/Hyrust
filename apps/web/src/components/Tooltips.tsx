import { useEffect, useState, type CSSProperties } from "react";

// One tooltip layer for the whole app. Any element with a `title` gets a
// styled tooltip instead of the browser's: on hover (after a short pause)
// or keyboard focus, the title moves into `data-tip` so the browser shows
// nothing, and the layer draws it below the element (above when there is
// no room), clamped to the window. It goes on a press, a key, a scroll or
// when the pointer leaves. Markup elsewhere keeps using `title`.

const SHOW_AFTER_MS = 350;
const GAP = 8;
const MARGIN = 8;

interface Tip {
  text: string;
  x: number;
  y: number;
  above: boolean;
}

function tipOf(target: EventTarget | null): HTMLElement | null {
  if (!(target instanceof Element)) return null;
  const el = target.closest<HTMLElement>("[title], [data-tip]");
  if (!el) return null;
  // Options and disabled controls do not get hover events reliably; the
  // text on the element is still worth showing from the parent's hover.
  const title = el.getAttribute("title");
  if (title !== null) {
    el.dataset.tip = title;
    el.removeAttribute("title");
  }
  return el.dataset.tip ? el : null;
}

export default function Tooltips() {
  const [tip, setTip] = useState<Tip | null>(null);

  useEffect(() => {
    let timer: number | null = null;
    let current: HTMLElement | null = null;

    const hide = () => {
      if (timer !== null) window.clearTimeout(timer);
      timer = null;
      current = null;
      setTip(null);
    };
    // Where the pointer is: a wide row's tooltip sits by the pointer, not
    // at the row's far-off middle. Keyboard focus has no pointer and uses
    // the element's middle.
    let pointerX: number | null = null;
    const place = (el: HTMLElement) => {
      const text = el.dataset.tip ?? "";
      if (!text) return hide();
      const r = el.getBoundingClientRect();
      const below = r.bottom + GAP;
      const above = window.innerHeight - r.bottom < 80 && r.top > 80;
      const anchor = pointerX === null ? r.left + r.width / 2 : Math.min(Math.max(pointerX, r.left), r.right);
      const x = Math.min(Math.max(anchor, MARGIN + 160), window.innerWidth - MARGIN - 160);
      setTip({ text, x, y: above ? r.top - GAP : below, above });
    };
    const show = (el: HTMLElement, delay: number) => {
      if (timer !== null) window.clearTimeout(timer);
      current = el;
      timer = window.setTimeout(() => {
        timer = null;
        if (current === el && el.isConnected) place(el);
      }, delay);
    };
    const onMove = (e: MouseEvent) => {
      pointerX = e.clientX;
    };
    const onOver = (e: MouseEvent) => {
      pointerX = e.clientX;
      const el = tipOf(e.target);
      if (!el) {
        if (current && !(e.target instanceof Node && current.contains(e.target))) hide();
        return;
      }
      if (el !== current) show(el, SHOW_AFTER_MS);
    };
    const onOut = (e: MouseEvent) => {
      if (!current) return;
      const to = e.relatedTarget;
      if (to instanceof Node && current.contains(to)) return;
      hide();
    };
    const onFocus = (e: FocusEvent) => {
      const el = tipOf(e.target);
      pointerX = null;
      if (el) show(el, 0);
    };
    document.addEventListener("mousemove", onMove);
    document.addEventListener("mouseover", onOver);
    document.addEventListener("mouseout", onOut);
    document.addEventListener("focusin", onFocus);
    document.addEventListener("focusout", hide);
    document.addEventListener("mousedown", hide, true);
    document.addEventListener("keydown", hide, true);
    document.addEventListener("scroll", hide, true);
    window.addEventListener("blur", hide);
    return () => {
      if (timer !== null) window.clearTimeout(timer);
      document.removeEventListener("mousemove", onMove);
      document.removeEventListener("mouseover", onOver);
      document.removeEventListener("mouseout", onOut);
      document.removeEventListener("focusin", onFocus);
      document.removeEventListener("focusout", hide);
      document.removeEventListener("mousedown", hide, true);
      document.removeEventListener("keydown", hide, true);
      document.removeEventListener("scroll", hide, true);
      window.removeEventListener("blur", hide);
    };
  }, []);

  if (!tip) return null;
  const style: CSSProperties = { left: tip.x, top: tip.y, transform: tip.above ? "translate(-50%, -100%)" : "translate(-50%, 0)" };
  return (
    <div className={"tooltip" + (tip.above ? " above" : "")} role="tooltip" style={style}>
      {tip.text}
    </div>
  );
}
