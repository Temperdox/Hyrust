import type { KeyboardEvent } from "react";

/// For something that is clicked but is not a button: reached with Tab,
/// pressed with Enter or Space. A key pressed on a control inside it is
/// that control's own.
export function pressable(act: () => void) {
  return {
    role: "button" as const,
    tabIndex: 0,
    onKeyDown: (e: KeyboardEvent) => {
      if (e.target !== e.currentTarget || (e.key !== "Enter" && e.key !== " ")) return;
      e.preventDefault();
      act();
    },
  };
}
