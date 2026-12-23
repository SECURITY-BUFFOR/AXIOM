import { fileURLToPath, URL } from 'node:url';
import { defineConfig } from 'vite';
import vue from '@vitejs/plugin-vue';
import vuetify from 'vite-plugin-vuetify';

// The backend serves `web/dist/index.html` as the SPA entry and `web/dist/static/` under `/static/`.
// Vite therefore emits into `dist/static` with base `/static/`; `scripts/finalize-dist.mjs` lifts index.html.
export default defineConfig({
  base: '/static/',
  define: { 'process.env.IS_PREACT': JSON.stringify('false') },
  plugins: [vue(), vuetify({ autoImport: true, styles: { configFile: 'src/vuetify-settings.scss' } })],
  resolve: {
    alias: { '@': fileURLToPath(new URL('./src', import.meta.url)) },
  },
  build: {
    outDir: '../dist/static',
    emptyOutDir: true,
    sourcemap: false,
    assetsDir: 'assets',
  },
  server: {
    port: 3000,
    proxy: {
      '/api': { target: 'http://127.0.0.1:8000', changeOrigin: false, ws: true },
      '/admin': { target: 'http://127.0.0.1:8000', changeOrigin: false },
    },
  },
});
