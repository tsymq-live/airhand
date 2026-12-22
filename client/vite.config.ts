import { readFileSync } from "node:fs";
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

const { version: appVersion } = JSON.parse(readFileSync(new URL("./package.json", import.meta.url), "utf8")) as { version: string };

const desktop = !!process.env.TAURI_ENV_PLATFORM;
if (!desktop) await import("./scripts/build-riv-web.mjs");

export default defineConfig({
  plugins: [react()],
  define: {
    "import.meta.env.AIRHAND_DESKTOP": desktop,
    __APP_VERSION__: JSON.stringify(appVersion),
  },
  base: "./",
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    watch: { ignored: ["**/src-tauri/**"] },
    proxy: { "/ws": { target: "http://127.0.0.1:8090", ws: true } },
  },
  build: {
    target: "es2023",
    assetsInlineLimit: 0,
    chunkSizeWarningLimit: 800,
  },
  worker: {
    format: "es",
    // libopus-wasm dynamically imports node:module only under Node; browsers don't need a polyfill.
    rolldownOptions: { external: ["node:module"] },
  },
});
