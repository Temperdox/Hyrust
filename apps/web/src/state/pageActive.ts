import { createContext, useContext } from "react";

/// Whether the page a component sits in is the one on screen. Open pages
/// stay mounted behind the one shown; what they have loaded stays, but
/// they do not load again on every change to the library until they are
/// looked at.
export const PageActive = createContext(true);

export function usePageActive(): boolean {
  return useContext(PageActive);
}
