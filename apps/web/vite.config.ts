import { execSync } from "node:child_process";
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

function buildId(): string {
  // A container build has no .git; the Dockerfile passes the id in.
  if (process.env.BUILD_ID) return process.env.BUILD_ID;
  try {
    const hash = execSync("git rev-parse --short HEAD", { stdio: ["ignore", "pipe", "ignore"] }).toString().trim();
    const dirty = execSync("git status --porcelain", { stdio: ["ignore", "pipe", "ignore"] }).toString().trim() !== "";
    return hash + (dirty ? "+" : "");
  } catch {
    return new Date().toISOString().slice(0, 16);
  }
}

// In development the Vite server proxies the API to a local hyrustd so the
// app runs on one origin, exactly as it does when hyrustd serves the build.
export default defineConfig({
  plugins: [react()],
  define: {
    __BUILD_ID__: JSON.stringify(buildId()),
  },
  server: {
    port: 5173,
    proxy: {
      "/api": {
        target: process.env.HYRUST_SERVER ?? "http://127.0.0.1:8787",
        changeOrigin: true,
      },
    },
  },
  build: {
    outDir: "dist",
    sourcemap: false,
  },
});
