import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import App from "./App";
import { PageBoundary } from "./components/PageBoundary";
import { applyTheme, loadTheme } from "./state/theme";

applyTheme(loadTheme());

const queryClient = new QueryClient({
  defaultOptions: {
    queries: { retry: 1, staleTime: 10_000, refetchOnWindowFocus: false },
  },
});

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <QueryClientProvider client={queryClient}>
      <PageBoundary>
        <App />
      </PageBoundary>
    </QueryClientProvider>
  </StrictMode>,
);
