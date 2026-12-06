/// Put text on the clipboard. The clipboard API is only there on https and
/// localhost; the app is often opened over plain http on a home network,
/// so fall back to copying from a hidden text box.
export function copyText(text: string): void {
  if (navigator.clipboard && window.isSecureContext) {
    void navigator.clipboard.writeText(text).catch(() => copyByBox(text));
    return;
  }
  copyByBox(text);
}

function copyByBox(text: string): void {
  const box = document.createElement("textarea");
  box.value = text;
  box.setAttribute("readonly", "");
  box.style.position = "fixed";
  box.style.opacity = "0";
  document.body.appendChild(box);
  box.select();
  try {
    document.execCommand("copy");
  } finally {
    box.remove();
  }
}
