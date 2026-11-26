import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
// @ts-expect-error type error without @types/node package
import process from "node:process";
const host = process.env.TAURI_DEV_HOST;

// https://vite.dev/config/
export default defineConfig(() => ({
  plugins: [react(), tailwindcss()],
  build: {
    rolldownOptions: {
      input: { main: "index.html", capsule: "capsule.html", askCard: "ask-card.html" },
      output: {
        codeSplitting: {
          groups: [
            {
              name: "react-vendor",
              test: /[\\/]node_modules[\\/](react|react-dom|scheduler|use-sync-external-store)[\\/]/,
              priority: 40,
            },
            {
              name: "charts-vendor",
              test: /[\\/]node_modules[\\/](recharts|d3-[^\\/]+|victory-vendor|decimal\.js-light|internmap|delaunator|robust-predicates|es-toolkit|redux|@reduxjs|reselect|immer)[\\/]/,
              priority: 30,
              includeDependenciesRecursively: false,
            },
            {
              name: "motion-vendor",
              test: /[\\/]node_modules[\\/](motion|motion-dom|motion-utils|framer-motion)[\\/]/,
              priority: 30,
            },
            {
              name: "ui-vendor",
              test: /[\\/]node_modules[\\/](@base-ui|@floating-ui|sonner|next-themes|tabbable)[\\/]/,
              priority: 30,
            },
            {
              name: "icons-vendor",
              test: /[\\/]node_modules[\\/]@hugeicons[\\/]/,
              priority: 30,
            },
            {
              name: "i18n-vendor",
              test: /[\\/]node_modules[\\/](i18next|react-i18next|html-parse-stringify)[\\/]/,
              priority: 30,
            },
            {
              name: "locales",
              test: /[\\/]src[\\/]i18n[\\/]locales[\\/]/,
              priority: 25,
            },
          ],
        },
      },
    },
  },
  resolve: {
    tsconfigPaths: true,
  },

  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      ignored: ["**/src-tauri/**"],
    },
  },
}));
