// <mermaid-diagram :text> or <mermaid-diagram>…</mermaid-diagram>: Mermaid diagram as inline SVG
// that the paged-media engine can draw: labels are SVG text, never <foreignObject>.
import mermaid from 'mermaid';
import { defineComponent, h, shallowRef, watch } from 'vue';
import { job } from '../context';
import { errorText } from '../messages';
import { track } from '../tasks';

const SVG_NS = 'http://www.w3.org/2000/svg';
let initialized = false;
let counter = 0;

function init(): void {
  if (initialized) return;
  initialized = true;
  mermaid.initialize({
    startOnLoad: false,
    securityLevel: 'strict',
    htmlLabels: false,
    flowchart: { htmlLabels: false },
    class: { htmlLabels: false },
    state: { htmlLabels: false } as Record<string, unknown>,
    deterministicIds: true,
  } as Parameters<typeof mermaid.initialize>[0]);
}

/** Text lines of a foreignObject label (line breaks at <br> and block elements). */
function labelLines(fo: Element): string[] {
  const parts: string[] = [];
  let line = '';
  const walk = (node: Node) => {
    if (node.nodeType === Node.TEXT_NODE) {
      line += node.textContent ?? '';
      return;
    }
    if (node.nodeType !== Node.ELEMENT_NODE) return;
    const tag = (node as Element).localName.toLowerCase();
    if (tag === 'br') {
      parts.push(line);
      line = '';
      return;
    }
    const block = tag === 'div' || tag === 'p' || tag === 'li';
    if (block && line.trim()) {
      parts.push(line);
      line = '';
    }
    node.childNodes.forEach(walk);
    if (block && line.trim()) {
      parts.push(line);
      line = '';
    }
  };
  walk(fo);
  if (line.trim()) parts.push(line);
  return parts.map((p) => p.replace(/\s+/g, ' ').trim()).filter(Boolean);
}

/** Replaces any remaining <foreignObject> with centred SVG text holding its label text. */
function replaceForeignObjects(svg: SVGSVGElement): void {
  for (const fo of Array.from(svg.getElementsByTagName('foreignObject'))) {
    const x = Number.parseFloat(fo.getAttribute('x') ?? '0') || 0;
    const y = Number.parseFloat(fo.getAttribute('y') ?? '0') || 0;
    const width = Number.parseFloat(fo.getAttribute('width') ?? '0') || 0;
    const height = Number.parseFloat(fo.getAttribute('height') ?? '0') || 0;
    const lines = labelLines(fo);
    const text = document.createElementNS(SVG_NS, 'text');
    text.setAttribute('x', String(x + width / 2));
    text.setAttribute('y', String(y + height / 2 - ((lines.length - 1) * 1.2 * 16) / 2));
    text.setAttribute('text-anchor', 'middle');
    text.setAttribute('dominant-baseline', 'central');
    lines.forEach((content, i) => {
      const tspan = document.createElementNS(SVG_NS, 'tspan');
      tspan.setAttribute('x', String(x + width / 2));
      if (i > 0) tspan.setAttribute('dy', '1.2em');
      tspan.textContent = content;
      text.appendChild(tspan);
    });
    fo.replaceWith(text);
  }
}

/**
 * Moves `text-anchor` from inline styles and the diagram's <style> rules onto the elements as
 * attributes: the paged-media engine supports the presentation attribute but not the CSS property.
 */
function inlineTextAnchors(svg: Element): void {
  // Inline styles win over presentation attributes, so their value replaces any attribute.
  for (const el of Array.from(svg.querySelectorAll('[style*="text-anchor"]'))) {
    const style = el.getAttribute('style') ?? '';
    const m = /text-anchor\s*:\s*([^;]+)/.exec(style);
    if (m) el.setAttribute('text-anchor', m[1].trim());
    el.setAttribute('style', style.replace(/text-anchor\s*:\s*[^;]*;?\s*/g, '').trim());
  }
  for (const style of Array.from(svg.getElementsByTagName('style'))) {
    const css = style.textContent ?? '';
    if (!css.includes('text-anchor')) continue;
    const sheet = new CSSStyleSheet();
    try {
      sheet.replaceSync(css);
    } catch {
      continue;
    }
    for (const rule of Array.from(sheet.cssRules)) {
      if (!(rule instanceof CSSStyleRule)) continue;
      const anchor = rule.style.getPropertyValue('text-anchor').trim();
      if (!anchor) continue;
      let matches: Element[] = [];
      try {
        matches = Array.from(svg.querySelectorAll(rule.selectorText));
      } catch {
        continue;
      }
      for (const el of matches) if (!el.hasAttribute('text-anchor')) el.setAttribute('text-anchor', anchor);
    }
    style.textContent = css.replace(/text-anchor\s*:\s*[^;}]*;?/g, '');
  }
}

async function renderDiagram(source: string): Promise<string> {
  init();
  const id = `mermaid-svg-${++counter}`;
  try {
    const { svg } = await mermaid.render(id, source);
    const doc = new DOMParser().parseFromString(svg, 'image/svg+xml');
    const root = doc.documentElement;
    if (root.localName !== 'svg') throw new Error('Mermaid did not produce an SVG image');
    replaceForeignObjects(root as unknown as SVGSVGElement);
    inlineTextAnchors(root);
    return new XMLSerializer().serializeToString(root);
  } finally {
    // Mermaid leaves its temporary elements in the page when rendering fails.
    document.getElementById(id)?.remove();
    document.getElementById(`d${id}`)?.remove();
    document.getElementById(`i${id}`)?.remove();
  }
}

export const MermaidDiagram = defineComponent({
  name: 'mermaid-diagram',
  props: {
    text: { type: null, default: '' },
  },
  setup(props) {
    const svg = shallowRef<string>('');
    watch(
      () => String(props.text ?? ''),
      (source) => {
        if (!source.trim()) {
          svg.value = '';
          return;
        }
        void track(
          'mermaid-diagram',
          renderDiagram(source).then(
            (result) => {
              svg.value = result;
            },
            (err) => {
              svg.value = '';
              const excerpt = source.length > 200 ? `${source.slice(0, 200)}…` : source;
              job().log.warning('Mermaid diagram could not be rendered', `${errorText(err)}\n\nDiagram: ${excerpt}`);
            },
          ),
        );
      },
      { immediate: true },
    );
    return () => h('div', { class: 'mermaid-diagram', innerHTML: svg.value });
  },
});
