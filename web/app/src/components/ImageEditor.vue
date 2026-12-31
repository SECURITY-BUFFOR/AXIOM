<template>
  <v-dialog :model-value="modelValue" fullscreen :scrim="false" transition="fade-transition" @update:model-value="close">
    <div class="img-editor" tabindex="-1" @keydown="onKey">
      <header class="img-bar">
        <span class="ax-h3 mr-2 text-truncate" style="max-width: 220px">{{ name || 'Image' }}</span>
        <div class="img-tools" role="toolbar" aria-label="Drawing tools">
          <v-tooltip v-for="t in TOOLS" :key="t.id" :text="`${t.label} (${t.key})`">
            <template #activator="{ props: p }">
              <v-btn v-bind="p" :icon="t.icon" size="small" :variant="tool === t.id ? 'tonal' : 'text'" :color="tool === t.id ? 'primary' : undefined" :aria-label="t.label" :aria-pressed="tool === t.id" @click="tool = t.id" />
            </template>
          </v-tooltip>
          <span class="img-sep" />
          <v-tooltip text="Rotate right">
            <template #activator="{ props: p }"><v-btn v-bind="p" icon="mdi-rotate-right" size="small" variant="text" aria-label="Rotate right" @click="rotate" /></template>
          </v-tooltip>
          <span class="img-sep" />
          <button
            v-for="c in COLORS"
            :key="c"
            type="button"
            class="img-swatch"
            :class="{ 'img-swatch--on': color === c }"
            :style="{ background: c }"
            :aria-label="`Colour ${c}`"
            @click="color = c"
          />
          <span class="img-sep" />
          <v-btn-toggle v-model="width" mandatory density="compact" variant="text" aria-label="Line width">
            <v-btn v-for="w in WIDTHS" :key="w" :value="w" size="small" :aria-label="`Width ${w}`"><span class="img-width" :style="{ height: `${Math.max(2, w / 2)}px` }" /></v-btn>
          </v-btn-toggle>
        </div>
        <v-spacer />
        <v-btn icon="mdi-undo" size="small" variant="text" :disabled="index === 0" aria-label="Undo" title="Undo (Ctrl+Z)" @click="undo" />
        <v-btn icon="mdi-redo" size="small" variant="text" :disabled="index >= history.length - 1" aria-label="Redo" title="Redo (Ctrl+Shift+Z)" @click="redo" />
        <v-btn variant="text" class="ml-2" @click="close">Cancel</v-btn>
        <v-btn color="primary" variant="flat" class="ml-1" :loading="saving" :disabled="index === 0 || !!error" @click="save">Save image</v-btn>
      </header>
      <div ref="stage" class="img-stage">
        <div v-if="error" class="muted pa-8">{{ error }}</div>
        <div v-else-if="!loaded" class="pa-8"><v-progress-circular indeterminate /></div>
        <div v-show="loaded && !error" class="img-canvas-wrap" :style="{ width: `${dispW}px`, height: `${dispH}px` }">
          <canvas
            ref="canvas"
            class="img-canvas"
            :class="`img-canvas--${tool}`"
            :style="{ width: `${dispW}px`, height: `${dispH}px` }"
            @pointerdown="down"
            @pointermove="move"
            @pointerup="up"
            @pointercancel="up"
          />
          <input
            v-if="textDraft"
            ref="textInput"
            v-model="textDraft.text"
            class="img-text-input"
            :style="{ left: `${textDraft.x * scale}px`, top: `${textDraft.y * scale}px`, color: textDraft.color, fontSize: `${textDraft.size * scale}px` }"
            placeholder="Type, then Enter"
            @keydown.enter.prevent="commitText"
            @keydown.esc.stop.prevent="textDraft = null"
            @blur="commitText"
          />
        </div>
      </div>
      <footer class="img-foot ax-meta">
        <span>{{ hint }}</span>
        <v-spacer />
        <span v-if="loaded">{{ current.base.width }} × {{ current.base.height }} px</span>
      </footer>
    </div>
  </v-dialog>
</template>

<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, shallowRef, watch } from 'vue';

// Annotate screenshots for reports: shapes stay editable until saved (undo/redo works on
// whole states); crop and rotate flatten what is drawn so far into the image.

const props = defineProps<{ modelValue: boolean; src: string; name?: string }>();
const emit = defineEmits<{ (e: 'update:modelValue', v: boolean): void; (e: 'save', blob: Blob): void }>();

type Tool = 'rect' | 'ellipse' | 'arrow' | 'pen' | 'text' | 'highlight' | 'pixelate' | 'redact' | 'crop';
type Box = { x: number; y: number; w: number; h: number };
type Shape =
  | ({ kind: 'rect' | 'ellipse'; color: string; width: number } & Box)
  | ({ kind: 'highlight'; color: string } & Box)
  | ({ kind: 'pixelate' | 'redact' } & Box)
  | { kind: 'arrow'; x1: number; y1: number; x2: number; y2: number; color: string; width: number }
  | { kind: 'pen'; points: [number, number][]; color: string; width: number }
  | { kind: 'text'; x: number; y: number; text: string; color: string; size: number };
type State = { base: HTMLCanvasElement; shapes: Shape[] };

const TOOLS: { id: Tool; icon: string; label: string; key: string; hint: string }[] = [
  { id: 'rect', icon: 'mdi-rectangle-outline', label: 'Rectangle', key: 'R', hint: 'Drag to frame an area.' },
  { id: 'ellipse', icon: 'mdi-ellipse-outline', label: 'Ellipse', key: 'E', hint: 'Drag to circle an area.' },
  { id: 'arrow', icon: 'mdi-arrow-top-right', label: 'Arrow', key: 'A', hint: 'Drag from the tail to the tip.' },
  { id: 'pen', icon: 'mdi-draw', label: 'Pen', key: 'P', hint: 'Draw freehand.' },
  { id: 'text', icon: 'mdi-format-text', label: 'Text', key: 'T', hint: 'Click where the text goes, type, then press Enter.' },
  { id: 'highlight', icon: 'mdi-marker', label: 'Highlight', key: 'H', hint: 'Drag over text to highlight it.' },
  { id: 'pixelate', icon: 'mdi-blur', label: 'Pixelate', key: 'B', hint: 'Drag over sensitive data to pixelate it.' },
  { id: 'redact', icon: 'mdi-square', label: 'Redact', key: 'X', hint: 'Drag over sensitive data to black it out.' },
  { id: 'crop', icon: 'mdi-crop', label: 'Crop', key: 'C', hint: 'Drag the area to keep; it is cropped when you let go.' },
];
const COLORS = ['#e53935', '#fb8c00', '#fdd835', '#43a047', '#1e88e5', '#8e24aa', '#212121', '#ffffff'];
const WIDTHS = [2, 4, 8];

const tool = ref<Tool>('rect');
const color = ref(COLORS[0]);
const width = ref(4);
const loaded = ref(false);
const error = ref('');
const saving = ref(false);
const canvas = ref<HTMLCanvasElement>();
const stage = ref<HTMLElement>();
const textInput = ref<HTMLInputElement>();
const history = shallowRef<State[]>([]);
const index = ref(0);
const current = computed(() => history.value[index.value]);
const draft = shallowRef<Shape | (Box & { kind: 'crop' }) | null>(null);
const textDraft = ref<{ x: number; y: number; text: string; color: string; size: number } | null>(null);
const scale = ref(1);
const dispW = computed(() => (current.value ? Math.round(current.value.base.width * scale.value) : 0));
const dispH = computed(() => (current.value ? Math.round(current.value.base.height * scale.value) : 0));
const hint = computed(() => TOOLS.find((t) => t.id === tool.value)?.hint ?? '');

/** Also with Escape, which is easily pressed to get rid of a text field. */
function close() {
  if (index.value && !window.confirm('Close without saving what you drew?')) return;
  emit('update:modelValue', false);
}

// ---- loading ----
let turn = 0;
watch(
  () => [props.modelValue, props.src] as const,
  async ([open, src]) => {
    // A picture that was asked for before and comes late is not the one that is saved here.
    const mine = ++turn;
    if (!open) return;
    loaded.value = false;
    error.value = '';
    try {
      const res = await fetch(src, { credentials: 'same-origin' });
      if (!res.ok) throw new Error(`The image could not be loaded (HTTP ${res.status}).`);
      const bitmap = await createImageBitmap(await res.blob());
      if (mine !== turn) return;
      const base = makeCanvas(bitmap.width, bitmap.height);
      base.getContext('2d')!.drawImage(bitmap, 0, 0);
      history.value = [{ base, shapes: [] }];
      index.value = 0;
      loaded.value = true;
      await nextTick();
      fit();
      render();
    } catch (e) {
      if (mine === turn) error.value = (e as Error).message || 'The image could not be loaded.';
    }
  },
  { immediate: true },
);

function makeCanvas(w: number, h: number) {
  const c = document.createElement('canvas');
  c.width = w;
  c.height = h;
  return c;
}

function fit() {
  if (!stage.value || !current.value) return;
  const r = stage.value.getBoundingClientRect();
  // Fill the stage; small screenshots may grow up to 2x so they are easy to annotate.
  scale.value = Math.min(2, (r.width - 48) / current.value.base.width, (r.height - 48) / current.value.base.height);
}
const onResize = () => (fit(), render());
// Cropping, rotating, and taking either back give the picture another size.
watch(() => current.value && [current.value.base.width, current.value.base.height].join(), () => nextTick(fit));
window.addEventListener('resize', onResize);
onBeforeUnmount(() => {
  window.removeEventListener('resize', onResize);
  cancelAnimationFrame(frame);
});

// ---- drawing ----
function norm(b: Box): Box {
  return { x: Math.min(b.x, b.x + b.w), y: Math.min(b.y, b.y + b.h), w: Math.abs(b.w), h: Math.abs(b.h) };
}

function drawShape(ctx: CanvasRenderingContext2D, s: Shape, base: HTMLCanvasElement) {
  ctx.save();
  ctx.lineCap = 'round';
  ctx.lineJoin = 'round';
  switch (s.kind) {
    case 'rect': {
      const b = norm(s);
      ctx.strokeStyle = s.color;
      ctx.lineWidth = s.width;
      ctx.strokeRect(b.x, b.y, b.w, b.h);
      break;
    }
    case 'ellipse': {
      const b = norm(s);
      ctx.strokeStyle = s.color;
      ctx.lineWidth = s.width;
      ctx.beginPath();
      ctx.ellipse(b.x + b.w / 2, b.y + b.h / 2, b.w / 2, b.h / 2, 0, 0, Math.PI * 2);
      ctx.stroke();
      break;
    }
    case 'highlight': {
      const b = norm(s);
      ctx.globalAlpha = 0.35;
      ctx.fillStyle = s.color;
      ctx.fillRect(b.x, b.y, b.w, b.h);
      break;
    }
    case 'redact': {
      const b = norm(s);
      ctx.fillStyle = '#000';
      ctx.fillRect(b.x, b.y, b.w, b.h);
      break;
    }
    case 'pixelate': {
      const b = norm(s);
      if (b.w < 1 || b.h < 1) break;
      // Text can be computed back from blocks that have the colours of the picture, so only one
      // colour for the whole area comes from there; the pattern is the same for every picture.
      const colour = makeCanvas(1, 1).getContext('2d')!;
      colour.imageSmoothingQuality = 'high';
      colour.drawImage(base, b.x, b.y, b.w, b.h, 0, 0, 1, 1);
      const [red, green, blue] = colour.getImageData(0, 0, 1, 1).data;
      const block = Math.max(6, Math.round(Math.min(b.w, b.h) / 8));
      ctx.beginPath();
      ctx.rect(b.x, b.y, b.w, b.h);
      ctx.clip();
      for (let row = 0; row * block < b.h; row++) {
        for (let col = 0; col * block < b.w; col++) {
          const shade = ((row * 7 + col * 13 + row * col * 5) % 11) * 8 - 40;
          ctx.fillStyle = `rgb(${red + shade}, ${green + shade}, ${blue + shade})`;
          ctx.fillRect(b.x + col * block, b.y + row * block, block, block);
        }
      }
      break;
    }
    case 'arrow': {
      const { x1, y1, x2, y2 } = s;
      const head = Math.max(10, s.width * 4);
      const angle = Math.atan2(y2 - y1, x2 - x1);
      ctx.strokeStyle = s.color;
      ctx.fillStyle = s.color;
      ctx.lineWidth = s.width;
      ctx.beginPath();
      ctx.moveTo(x1, y1);
      ctx.lineTo(x2 - Math.cos(angle) * head * 0.7, y2 - Math.sin(angle) * head * 0.7);
      ctx.stroke();
      ctx.beginPath();
      ctx.moveTo(x2, y2);
      ctx.lineTo(x2 - head * Math.cos(angle - Math.PI / 7), y2 - head * Math.sin(angle - Math.PI / 7));
      ctx.lineTo(x2 - head * Math.cos(angle + Math.PI / 7), y2 - head * Math.sin(angle + Math.PI / 7));
      ctx.closePath();
      ctx.fill();
      break;
    }
    case 'pen': {
      if (s.points.length < 2) break;
      ctx.strokeStyle = s.color;
      ctx.lineWidth = s.width;
      ctx.beginPath();
      ctx.moveTo(s.points[0][0], s.points[0][1]);
      for (const [x, y] of s.points.slice(1)) ctx.lineTo(x, y);
      ctx.stroke();
      break;
    }
    case 'text': {
      ctx.font = `600 ${s.size}px 'IBM Plex Sans', sans-serif`;
      ctx.textBaseline = 'top';
      // A thin outline keeps text readable on any background.
      ctx.lineWidth = Math.max(2, s.size / 8);
      ctx.strokeStyle = s.color === '#ffffff' ? '#000' : '#fff';
      ctx.strokeText(s.text, s.x, s.y);
      ctx.fillStyle = s.color;
      ctx.fillText(s.text, s.x, s.y);
      break;
    }
  }
  ctx.restore();
}

/** The image with its shapes, at full resolution. */
function flatten(state: State): HTMLCanvasElement {
  const out = makeCanvas(state.base.width, state.base.height);
  const ctx = out.getContext('2d')!;
  ctx.drawImage(state.base, 0, 0);
  for (const s of state.shapes) drawShape(ctx, s, state.base);
  return out;
}

let frame = 0;
/** Draws the picture once for each frame of the screen, however often the mouse moves meanwhile. */
function render() {
  frame ||= requestAnimationFrame(() => {
    frame = 0;
    draw();
  });
}
function draw() {
  const c = canvas.value;
  const st = current.value;
  if (!c || !st) return;
  c.width = st.base.width;
  c.height = st.base.height;
  const ctx = c.getContext('2d')!;
  ctx.drawImage(st.base, 0, 0);
  for (const s of st.shapes) drawShape(ctx, s, st.base);
  const d = draft.value;
  if (d && d.kind === 'crop') {
    const b = norm(d);
    ctx.save();
    ctx.fillStyle = 'rgba(0,0,0,0.5)';
    ctx.fillRect(0, 0, c.width, b.y);
    ctx.fillRect(0, b.y + b.h, c.width, c.height - b.y - b.h);
    ctx.fillRect(0, b.y, b.x, b.h);
    ctx.fillRect(b.x + b.w, b.y, c.width - b.x - b.w, b.h);
    ctx.setLineDash([6 / scale.value, 4 / scale.value]);
    ctx.strokeStyle = '#fff';
    ctx.lineWidth = 1 / scale.value;
    ctx.strokeRect(b.x, b.y, b.w, b.h);
    ctx.restore();
  } else if (d) {
    drawShape(ctx, d as Shape, st.base);
  }
}
watch([index, history, scale], () => nextTick(render));

function push(state: State) {
  history.value = [...history.value.slice(0, index.value + 1), state];
  index.value = history.value.length - 1;
}
function addShape(s: Shape) {
  push({ base: current.value.base, shapes: [...current.value.shapes, s] });
}
function undo() {
  if (index.value > 0) index.value -= 1;
}
function redo() {
  if (index.value < history.value.length - 1) index.value += 1;
}

// ---- pointer ----
let dragging = false;
function point(e: PointerEvent): [number, number] {
  const r = canvas.value!.getBoundingClientRect();
  const x = Math.round((e.clientX - r.left) / scale.value);
  const y = Math.round((e.clientY - r.top) / scale.value);
  return [Math.max(0, Math.min(current.value.base.width, x)), Math.max(0, Math.min(current.value.base.height, y))];
}
function down(e: PointerEvent) {
  if (!current.value) return;
  const [x, y] = point(e);
  if (tool.value === 'text') {
    if (textDraft.value) commitText();
    textDraft.value = { x, y, text: '', color: color.value, size: Math.max(14, width.value * 5) };
    void nextTick(() => textInput.value?.focus());
    return;
  }
  dragging = true;
  canvas.value!.setPointerCapture(e.pointerId);
  const c = color.value;
  const w = width.value;
  switch (tool.value) {
    case 'pen':
      draft.value = { kind: 'pen', points: [[x, y]], color: c, width: w };
      break;
    case 'arrow':
      draft.value = { kind: 'arrow', x1: x, y1: y, x2: x, y2: y, color: c, width: w };
      break;
    case 'rect':
    case 'ellipse':
      draft.value = { kind: tool.value, x, y, w: 0, h: 0, color: c, width: w };
      break;
    case 'highlight':
      draft.value = { kind: 'highlight', x, y, w: 0, h: 0, color: c === '#ffffff' ? '#fdd835' : c };
      break;
    default:
      draft.value = { kind: tool.value, x, y, w: 0, h: 0 } as Shape;
  }
}
function move(e: PointerEvent) {
  const d = draft.value;
  if (!dragging || !d) return;
  const [x, y] = point(e);
  if (d.kind === 'pen') draft.value = { ...d, points: [...d.points, [x, y]] };
  else if (d.kind === 'arrow') draft.value = { ...d, x2: x, y2: y };
  else if ('w' in d) draft.value = { ...d, w: x - d.x, h: y - d.y };
  render();
}
function up() {
  if (!dragging) return;
  dragging = false;
  const d = draft.value;
  draft.value = null;
  if (!d) return;
  if (d.kind === 'crop') {
    const b = norm(d);
    if (b.w >= 4 && b.h >= 4) {
      const flat = flatten(current.value);
      const base = makeCanvas(b.w, b.h);
      base.getContext('2d')!.drawImage(flat, b.x, b.y, b.w, b.h, 0, 0, b.w, b.h);
      push({ base, shapes: [] });
    }
    render();
    return;
  }
  const tiny = d.kind === 'pen' ? d.points.length < 2 : d.kind === 'arrow' ? Math.hypot(d.x2 - d.x1, d.y2 - d.y1) < 4 : 'w' in d && (Math.abs(d.w) < 3 || Math.abs(d.h) < 3);
  if (!tiny) addShape(d as Shape);
  else render();
}
function commitText() {
  const t = textDraft.value;
  textDraft.value = null;
  if (t && t.text.trim()) addShape({ kind: 'text', ...t, text: t.text.trim() });
}

function rotate() {
  const flat = flatten(current.value);
  const base = makeCanvas(flat.height, flat.width);
  const ctx = base.getContext('2d')!;
  ctx.translate(base.width, 0);
  ctx.rotate(Math.PI / 2);
  ctx.drawImage(flat, 0, 0);
  push({ base, shapes: [] });
}

function onKey(e: KeyboardEvent) {
  if (textDraft.value) return;
  const mod = e.ctrlKey || e.metaKey;
  if (mod && e.key.toLowerCase() === 'z') {
    e.preventDefault();
    if (e.shiftKey) redo();
    else undo();
    return;
  }
  if (mod && e.key.toLowerCase() === 'y') {
    e.preventDefault();
    redo();
    return;
  }
  if (mod || e.altKey) return;
  const t = TOOLS.find((x) => x.key.toLowerCase() === e.key.toLowerCase());
  if (t) tool.value = t.id;
}

async function save() {
  saving.value = true;
  try {
    const blob = await new Promise<Blob | null>((resolve) => flatten(current.value).toBlob(resolve, 'image/png'));
    if (blob) emit('save', blob);
  } finally {
    saving.value = false;
  }
}
</script>

<style scoped>
.img-editor { display: flex; flex-direction: column; height: 100vh; background: rgb(var(--v-theme-background)); outline: none; }
.img-bar { display: flex; align-items: center; gap: 4px; padding: 6px 12px; min-height: 52px; border-bottom: 1px solid var(--ax-line); background: rgb(var(--v-theme-surface)); flex-wrap: wrap; }
.img-tools { display: flex; align-items: center; gap: 2px; flex-wrap: wrap; }
.img-sep { width: 1px; height: 22px; background: var(--ax-line); margin: 0 8px; }
.img-swatch { width: 20px; height: 20px; border: 2px solid rgba(var(--v-theme-on-surface), 0.2); margin: 0 2px; cursor: pointer; padding: 0; }
.img-swatch--on { outline: 2px solid rgb(var(--v-theme-primary)); outline-offset: 2px; }
.img-width { display: inline-block; width: 18px; background: currentColor; }
.img-stage { flex: 1; min-height: 0; display: flex; align-items: center; justify-content: center; overflow: auto; padding: 24px;
  background-image: linear-gradient(45deg, rgba(var(--v-theme-on-surface), 0.04) 25%, transparent 25%, transparent 75%, rgba(var(--v-theme-on-surface), 0.04) 75%),
    linear-gradient(45deg, rgba(var(--v-theme-on-surface), 0.04) 25%, transparent 25%, transparent 75%, rgba(var(--v-theme-on-surface), 0.04) 75%);
  background-size: 20px 20px; background-position: 0 0, 10px 10px; }
.img-canvas-wrap { position: relative; flex-shrink: 0; box-shadow: 0 2px 16px rgba(0, 0, 0, 0.25); }
.img-canvas { display: block; touch-action: none; cursor: crosshair; }
.img-canvas--text { cursor: text; }
.img-text-input { position: absolute; background: rgba(0, 0, 0, 0.25); border: 1px dashed currentColor; outline: none; font-weight: 600; font-family: 'IBM Plex Sans', sans-serif; padding: 0 2px; min-width: 120px; }
.img-foot { display: flex; align-items: center; padding: 6px 16px; border-top: 1px solid var(--ax-line); background: rgb(var(--v-theme-surface)); }
</style>
