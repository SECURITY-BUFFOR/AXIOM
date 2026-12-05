// Builds the render bundle: one self-contained IIFE script, dist/bundle.js (see PROTOCOL.md).
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join } from 'node:path';
import { defineConfig, type Plugin } from 'vite';

const require = createRequire(import.meta.url);

/** Protocol version exposed as `AxiomRender.protocol`. */
const PROTOCOL_VERSION = 1;

/**
 * `virtual:katex-css`: KaTeX's stylesheet with only the WOFF font files, embedded as data URLs,
 * so the HTML handed to the paged-media engine needs no extra resources for math.
 */
function katexCss(): Plugin {
  const id = 'virtual:katex-css';
  return {
    name: 'axiom-katex-css',
    resolveId: (source) => (source === id ? `\0${id}` : null),
    load(loadId) {
      if (loadId !== `\0${id}`) return null;
      const cssPath = require.resolve('katex/dist/katex.min.css');
      const fontsDir = join(dirname(cssPath), 'fonts');
      const css = readFileSync(cssPath, 'utf8').replace(/src:([^;}]+)/g, (_all, sources: string) => {
        const woff = /url\(fonts\/([^)]+\.woff)\)/.exec(sources);
        if (!woff) return `src:${sources}`;
        const data = readFileSync(join(fontsDir, woff[1])).toString('base64');
        return `src:url(data:font/woff;base64,${data}) format("woff")`;
      });
      return `export default ${JSON.stringify(css)};`;
    },
  };
}

export default defineConfig({
  plugins: [katexCss()],
  define: {
    // Development build of Vue: template authoring warnings and expression checks are wanted.
    'process.env.NODE_ENV': JSON.stringify('development'),
    'process.env': '{}',
    __VUE_OPTIONS_API__: 'true',
    __VUE_PROD_DEVTOOLS__: 'false',
    __VUE_PROD_HYDRATION_MISMATCH_DETAILS__: 'false',
    __AXIOM_RENDER_PROTOCOL__: String(PROTOCOL_VERSION),
  },
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    target: 'es2022',
    sourcemap: false,
    minify: 'esbuild',
    chunkSizeWarningLimit: 20_000,
    reportCompressedSize: false,
    lib: {
      entry: 'src/main.ts',
      name: 'AxiomRenderBundle',
      formats: ['iife'],
      fileName: () => 'bundle.js',
    },
    rollupOptions: {
      output: { inlineDynamicImports: true },
    },
  },
});
