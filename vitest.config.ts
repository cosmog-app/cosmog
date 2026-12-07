import { defineConfig } from "vitest/config";
import solid from "vite-plugin-solid";

// Unit tests for frontend logic (no Tauri): the browser build of Solid, a jsdom window.
export default defineConfig({
  plugins: [solid()],
  resolve: { conditions: ["development", "browser"] },
  test: {
    environment: "jsdom",
    include: ["src/**/*.test.ts"],
  },
});
