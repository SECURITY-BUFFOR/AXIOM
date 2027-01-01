// <chart :config :width="15" :height="10" :chart-width? :chart-height?>: Chart.js chart drawn on
// an off-screen canvas and embedded as a PNG image of width × height centimetres.
import Chart from 'chart.js/auto';
import lodash from '../lodash';
import { defineComponent, h, shallowRef, watch, type PropType } from 'vue';
import { job } from '../context';
import { errorText } from '../messages';
import { track } from '../tasks';

/** Layout size of the chart canvas per centimetre of the printed image (CSS pixels). */
const PX_PER_CM = 50;
/** Canvas pixels per layout pixel: sharp in print (150 px per cm at the default size). */
const PIXEL_RATIO = 3;

function positive(value: unknown, fallback: number): number {
  const n = typeof value === 'string' ? Number.parseFloat(value) : (value as number);
  return typeof n === 'number' && Number.isFinite(n) && n > 0 ? n : fallback;
}

/** Stable key of a config object (functions by source), to redraw only on real changes. */
function configKey(value: unknown): string {
  try {
    return JSON.stringify(value, (_k, v) => (typeof v === 'function' ? `fn:${String(v)}` : v)) ?? '';
  } catch {
    return String(Math.random());
  }
}

/** Font families named anywhere in the config (`font: {family}`), plus Chart.js' default. */
function fontFamilies(config: unknown): Set<string> {
  const out = new Set<string>();
  const add = (value: unknown) => {
    if (typeof value !== 'string') return;
    for (const part of value.split(',')) {
      const name = part.trim().replace(/^["']|["']$/g, '').toLowerCase();
      if (name) out.add(name);
    }
  };
  const walk = (value: unknown, depth: number) => {
    if (depth > 20 || !value || typeof value !== 'object') return;
    for (const [k, v] of Object.entries(value as Record<string, unknown>)) {
      if (k === 'family') add(v);
      else walk(v, depth + 1);
    }
  };
  walk(config, 0);
  add((Chart.defaults.font as { family?: string }).family);
  return out;
}

/**
 * A canvas does not trigger web font downloads: load the design's font faces the chart names
 * before drawing, or the text would fall back to a default font.
 */
async function loadFonts(config: unknown): Promise<void> {
  const families = fontFamilies(config);
  if (!families.size || !document.fonts) return;
  const loads: Promise<unknown>[] = [];
  document.fonts.forEach((face) => {
    if (families.has(face.family.replace(/^["']|["']$/g, '').toLowerCase())) loads.push(face.load().catch(() => null));
  });
  await Promise.all(loads);
}

function drawChart(config: Record<string, unknown>, width: number, height: number): string {
  const cfg = lodash.cloneDeepWith(config, (v: unknown) => (typeof v === 'function' ? v : undefined)) as Record<string, unknown>;
  const options = (lodash.isPlainObject(cfg.options) ? cfg.options : {}) as Record<string, unknown>;
  cfg.options = { ...options, animation: false, responsive: false, maintainAspectRatio: false, devicePixelRatio: PIXEL_RATIO };
  const canvas = document.createElement('canvas');
  // Layout size; Chart.js multiplies the drawing buffer by the pixel ratio.
  canvas.width = width;
  canvas.height = height;
  canvas.style.width = `${width}px`;
  canvas.style.height = `${height}px`;
  const holder = document.createElement('div');
  holder.style.cssText = 'position:absolute;left:-100000px;top:0;';
  holder.appendChild(canvas);
  document.body.appendChild(holder);
  let chart: { draw(): void; destroy(): void } | null = null;
  try {
    chart = new Chart(canvas, cfg as never) as unknown as { draw(): void; destroy(): void };
    chart.draw();
    const image = canvas.toDataURL('image/png');
    // The browser makes no picture of a canvas that is larger than it can handle.
    if (image === 'data:,') throw new Error(`the chart is too large (${width} x ${height})`);
    return image;
  } finally {
    chart?.destroy();
    holder.remove();
  }
}

export const ChartComponent = defineComponent({
  name: 'chart',
  props: {
    config: { type: Object as PropType<Record<string, unknown>>, default: null },
    width: { type: [Number, String], default: 15 },
    height: { type: [Number, String], default: 10 },
    chartWidth: { type: [Number, String], default: null },
    chartHeight: { type: [Number, String], default: null },
  },
  setup(props) {
    const src = shallowRef<string | null>(null);
    const size = () => {
      const width = positive(props.width, 15);
      const height = positive(props.height, 10);
      return {
        width,
        height,
        pxWidth: Math.round(positive(props.chartWidth, width * PX_PER_CM)),
        pxHeight: Math.round(positive(props.chartHeight, height * PX_PER_CM)),
      };
    };
    watch(
      () => [configKey(props.config), props.width, props.height, props.chartWidth, props.chartHeight].join('|'),
      () => {
        const { pxWidth, pxHeight } = size();
        const config = props.config;
        void track(
          'chart',
          // Run outside the render cycle; Chart.js draws synchronously with animations off.
          Promise.resolve().then(async () => {
            try {
              if (!config || typeof config !== 'object') throw new Error('the config prop must be a Chart.js configuration object');
              await loadFonts(config);
              src.value = drawChart(config, pxWidth, pxHeight);
            } catch (err) {
              src.value = null;
              job().log.warning('Chart could not be rendered', errorText(err));
            }
          }),
        );
      },
      { immediate: true },
    );
    return () => {
      if (!src.value) return null;
      const { width, height } = size();
      return h('img', { class: 'chart', src: src.value, alt: '', style: { width: `${width}cm`, height: `${height}cm` } });
    };
  },
});
