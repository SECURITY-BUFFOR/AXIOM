// Checks for the PDF designer's editors: the report template compiled with Vue's compiler (as
// the renderer does), CSS syntax errors, JSON syntax, and references to missing assets.
import { compile } from '@vue/compiler-dom';
import { syntaxTree } from '@codemirror/language';
import type { Diagnostic } from '@codemirror/lint';
import type { EditorView } from '@codemirror/view';
import { decoded } from './format';

/** Bodies the renderer treats as raw text (markdown etc.): blanked so they are not parsed as template. */
const RAW_TEXT_TAGS = ['markdown', 'mermaid-diagram', 'math-latex'];
const RAW_BODY = new RegExp(`(<(${RAW_TEXT_TAGS.join('|')})(?:\\s[^>]*)?>)([\\s\\S]*?)(</\\2\\s*>)`, 'gi');

function blankRawBodies(text: string): string {
  return text.replace(RAW_BODY, (_m, open: string, _tag: string, body: string, close: string) => open + body.replace(/[^\n]/g, ' ') + close);
}

/** `/assets/name/<file>` references that are not among the design's assets. */
function missingAssets(text: string, assets: string[] | null): Diagnostic[] {
  if (!assets) return [];
  const out: Diagnostic[] = [];
  for (const m of text.matchAll(/\/assets\/name\/([^"'()\s?#]+)/g)) {
    const name = decoded(m[1]);
    if (!assets.includes(name)) {
      const from = m.index! + '/assets/name/'.length;
      out.push({ from, to: from + m[1].length, severity: 'warning', message: `No asset named “${name}”. Upload it under Assets or fix the name.` });
    }
  }
  return out;
}

export function lintTemplate(text: string, assets: string[] | null): Diagnostic[] {
  const out: Diagnostic[] = [];
  const source = blankRawBodies(text);
  const add = (err: { message: string; loc?: { start: { offset: number }; end: { offset: number } } | null }, severity: 'error' | 'warning') => {
    const from = Math.min(err.loc?.start.offset ?? 0, text.length);
    const to = Math.max(from, Math.min(err.loc?.end.offset ?? from, text.length));
    out.push({ from, to: to === from ? Math.min(text.length, from + 1) : to, severity, message: err.message });
  };
  try {
    compile(source, {
      whitespace: 'preserve',
      comments: true,
      isCustomElement: (tag) => tag === 'footnote',
      onError: (e) => add(e as never, 'error'),
      onWarn: (e) => add(e as never, 'warning'),
    });
  } catch (e) {
    out.push({ from: 0, to: Math.min(1, text.length), severity: 'error', message: (e as Error).message });
  }
  return [...out, ...missingAssets(text, assets)];
}

export function lintCss(view: EditorView, assets: string[] | null): Diagnostic[] {
  const out: Diagnostic[] = [];
  syntaxTree(view.state).iterate({
    enter: (node) => {
      if (node.type.isError) {
        const from = node.from;
        const to = Math.max(node.to, Math.min(view.state.doc.length, from + 1));
        out.push({ from, to, severity: 'error', message: 'CSS syntax error' });
      }
    },
  });
  return [...out, ...missingAssets(view.state.doc.toString(), assets)];
}

export function lintJson(text: string): Diagnostic[] {
  if (!text.trim()) return [];
  try {
    JSON.parse(text);
    return [];
  } catch (e) {
    const msg = (e as Error).message;
    const pos = /position (\d+)/.exec(msg);
    const from = pos ? Math.min(Number(pos[1]), text.length) : 0;
    return [{ from, to: Math.min(text.length, from + 1), severity: 'error', message: msg }];
  }
}
