import Select from "./Select";
import { useQuery } from "@tanstack/react-query";
import { useClient } from "../api/context";

/// Pick a network route for a job or subscription. Empty means "by domain":
/// the route whose domains match each request, else the default route.
export default function RouteSelect({
  value,
  onChange,
  id,
}: {
  value: string | null;
  onChange: (route: string | null) => void;
  id?: string;
}) {
  const client = useClient();
  const net = useQuery({ queryKey: ["network"], queryFn: () => client.network(), staleTime: 60_000 });
  const routes = net.data?.settings.routes ?? [];
  const known = routes.some((r) => r.name === value);
  return (
    <Select id={id} value={value ?? ""} onChange={(e) => onChange(e.target.value || null)} title="network route: which proxy the requests leave through">
      <option value="">by domain{net.data?.settings.default_route ? ` (default: ${net.data.settings.default_route})` : ""}</option>
      {routes.map((r) => (
        <option key={r.name} value={r.name}>
          {r.name}
          {r.note ? ` · ${r.note}` : ""}
        </option>
      ))}
      {value && !known && <option value={value}>{value} (missing)</option>}
    </Select>
  );
}
