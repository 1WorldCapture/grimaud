import react from "@vitejs/plugin-react";
import { defineConfig } from "electron-vite";

export default defineConfig({
  main: {},
  // 沙箱里的 preload 只能是 CommonJS
  preload: { build: { rollupOptions: { input: ["src/preload/index.ts", "src/preload/guide.ts", "src/preload/bar.ts"], output: { format: "cjs", entryFileNames: "[name].cjs" } } } },
  renderer: { plugins: [react()], build: { rollupOptions: { input: ["src/renderer/index.html", "src/renderer/guide.html", "src/renderer/bar.html"] } } },
});
