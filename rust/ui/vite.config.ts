import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// Tauri serves the built files from ./dist and loads http://localhost:1420 in dev.
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: { port: 1420, strictPort: true, host: process.env.TAURI_DEV_HOST || false },
  build: { outDir: "dist", emptyOutDir: true, target: "es2022" },
});
