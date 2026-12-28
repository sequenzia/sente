import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";

export default defineConfig({
  plugins: [react(), tailwindcss()],
  clearScreen: false,
  // The window only looks for the page at this address.
  server: { port: 5173, strictPort: true, watch: { ignored: ["**/src-tauri/**"] } },
});
