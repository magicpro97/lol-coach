import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import { resolve } from "node:path";

// Ba trang = ba cửa sổ Tauri: header.html (nhận chuột), log.html và cards.html (xuyên chuột).
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: { port: 5173, strictPort: true },
  build: {
    target: "chrome105", // WebView2 (Chromium) trên Windows
    modulePreload: { polyfill: false },
    cssCodeSplit: false,
    sourcemap: false,
    rollupOptions: {
      input: {
        header: resolve(__dirname, "header.html"),
        log: resolve(__dirname, "log.html"),
        cards: resolve(__dirname, "cards.html"),
      },
    },
  },
});
