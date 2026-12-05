import { createContext, useContext } from "react";
import { Client } from "./client";

export const ClientContext = createContext<Client | null>(null);

export function useClient(): Client {
  const c = useContext(ClientContext);
  if (!c) throw new Error("no client in context");
  return c;
}
