import { defineConfig } from "vite";

export default defineConfig({
  server: {
    port: 5173,
    headers: {
      // Enable SharedArrayBuffer / cross-origin isolation if needed for future WASM threads.
      "Cross-Origin-Opener-Policy": "same-origin",
      "Cross-Origin-Embedder-Policy": "require-corp",
    },
  },
  optimizeDeps: {
    exclude: ["./src/pkg/toki_app.js"],
  },
});
