// Preview harness (development only): serves preview/index.html, which renders the real App
// with the Tauri API replaced by fixtures, for screenshots in a plain browser.
//   npx vite --config vite.preview.config.ts      then open http://localhost:1431/
//   node preview/shoot.mjs                         captures the screenshot set (headless Edge)
// preview/public/sample.webm is generated locally (see preview/shoot.mjs) and not committed.
import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

const here = (p: string) => fileURLToPath(new URL(p, import.meta.url));

export default defineConfig({
  root: here("./preview"),
  publicDir: here("./preview/public"),
  plugins: [react()],
  resolve: {
    alias: {
      "@tauri-apps/api/core": here("./preview/mocks/core.ts"),
      "@tauri-apps/api/event": here("./preview/mocks/event.ts"),
      "@tauri-apps/api/window": here("./preview/mocks/window.ts"),
      "@tauri-apps/plugin-dialog": here("./preview/mocks/plugins.ts"),
      "@tauri-apps/plugin-shell": here("./preview/mocks/plugins.ts"),
    },
  },
  server: { port: 1431, strictPort: true, fs: { allow: [here(".")] } },
  clearScreen: false,
});
