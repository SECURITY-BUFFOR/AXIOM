// Drawing fonts are served from the build (scripts/finalize-dist.mjs copies them to
// /static/excalidraw/fonts). Excalidraw reads this global when its module is first evaluated,
// so main.ts imports this file before anything else; without it the fonts are requested from a
// CDN that the content security policy blocks.
(window as unknown as { EXCALIDRAW_ASSET_PATH?: string }).EXCALIDRAW_ASSET_PATH = '/static/excalidraw/';

export {};
