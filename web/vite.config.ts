import { defineConfig } from "vite";
import solid from "vite-plugin-solid";
import UnoCSS from "unocss/vite";

export default defineConfig({
  plugins: [solid(), UnoCSS()],
  server: {
    port: 4318,
    proxy: { "/api": "http://127.0.0.1:4317" },
  },
  preview: { port: 4318 },
});
