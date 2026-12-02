import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// Loaded by the app from its own `seahelm-canvas://` scheme, so every
// asset path is relative to index.html.
export default defineConfig({
  base: "./",
  plugins: [react()],
  define: { "process.env.IS_PREACT": JSON.stringify("false") },
  build: {
    outDir: "dist",
    emptyOutDir: true,
    chunkSizeWarningLimit: 8000,
  },
});
