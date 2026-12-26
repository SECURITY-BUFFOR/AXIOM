<template>
  <div class="computer" :class="{ 'computer--off': !on }" role="img" :aria-label="on ? 'An old desktop computer with the AXIOM symbol on its screen, drawn in typed characters' : 'An old desktop computer with its screen off, drawn in typed characters'">
    <pre class="art" aria-hidden="true"><span v-for="(row, y) in rows" :key="y" class="art-row"><i v-for="(run, x) in row" :key="x" :class="run.kind" :style="run.kind === 's' ? { '--d': Math.abs(y - 27) } : undefined">{{ run.text }}</i></span></pre>
    <pre v-if="on" class="symbol" aria-hidden="true"><span v-for="(row, y) in symbol" :key="y" class="art-row"><i v-for="(c, x) in row" :key="x" :style="{ '--i': c.charCodeAt(0) - 97 }">{{ c === ' ' ? ' ' : '#' }}</i></span></pre>
  </div>
</template>

<script setup lang="ts">
// The Security Buffor computer, one typed character per pixel, with the AXIOM symbol on its screen.
// assets/art/computer.txt: @ white  # grey  + shadow  * light  ~ screen
// assets/art/symbol.txt: half-size; its letters a to z are the order it is drawn in.
import computer from '@/assets/art/computer.txt?raw';
import symbolArt from '@/assets/art/symbol.txt?raw';

withDefaults(defineProps<{ on?: boolean }>(), { on: true });

const KIND: Record<string, string> = { '@': 'w', '#': 'g', '+': 'd', '*': 'r', '~': 's' };
const lines = (art: string) => art.trimEnd().split('\n');
const rows = lines(computer).map((line) => (line.match(/(.)\1*/g) ?? []).map((text) => ({ text: text[0] === '~' ? ' '.repeat(text.length) : text, kind: KIND[text[0]] ?? '' })));
const symbol = lines(symbolArt).map((line) => [...line]);
</script>

<style scoped>
.computer { position: relative; width: calc(92 * var(--c)); height: calc(92 * var(--c)); flex: none; }
.computer pre { margin: 0; font-family: 'IBM CGA', monospace !important; font-size: var(--c); line-height: 1; user-select: none; }
.computer i { font-style: normal; }
.art-row { display: block; height: 1em; }
.w { color: #fff; }
.g { color: #c0c0c0; }
.d { color: #808080; }
.r { color: rgb(var(--v-theme-primary)); }
.s { background: rgb(var(--v-theme-primary)); box-shadow: 0 1px rgb(var(--v-theme-primary)); }
.computer--off .r { color: #808080; }
.computer--off .s { background: none; box-shadow: none; }
.symbol { position: absolute; left: calc(36.5 * var(--c)); top: calc(22.5 * var(--c)); font-size: calc(var(--c) / 2) !important; color: rgb(var(--v-theme-on-primary)); }
@media (prefers-reduced-motion: no-preference) {
  /* The screen comes on from its middle row outwards, then the symbol is drawn. */
  .s { animation: light 1ms calc(300ms + var(--d) * 22ms) backwards; }
  .symbol i { animation: type 1ms calc(650ms + var(--i) * 45ms) backwards; }
}
@keyframes light { from { background: none; box-shadow: none; } }
@keyframes type { from { visibility: hidden; } }
</style>
