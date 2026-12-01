import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";

// The server serves web/dist at /, so the bundle needs no base path and hashed
// names, which is what lets it be cached immutably.
export default defineConfig({
  plugins: [react()],
  build: { outDir: "dist", sourcemap: true },
  server: {
    proxy: {
      "/api": "http://127.0.0.1:7433",
      "/ws": { target: "ws://127.0.0.1:7433", ws: true },
    },
  },
  test: { environment: "jsdom", include: ["src/**/*.test.ts", "src/**/*.test.tsx"] },
});
