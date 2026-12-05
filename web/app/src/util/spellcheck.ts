// LanguageTool spell checking for the markdown editor (through /api/v1/utils/spellcheck/).
// Markdown syntax, code, URLs, HTML and template expressions are sent as markup so only prose is
// checked; LanguageTool offsets refer to the whole text.

import { linter, type Action, type Diagnostic } from '@codemirror/lint';
import type { Extension } from '@codemirror/state';
import { api } from '@/api/client';

type Annotation = { text: string } | { markup: string; interpretAs?: string };

const MARKUP = new RegExp(
  [
    '```[\\s\\S]*?(?:```|$)', // fenced code
    '`[^`\\n]*`', // inline code
    '\\{\\{[\\s\\S]*?\\}\\}', // template expressions
    '<[^>\\n]+>', // HTML tags
    '!?\\[(?=[^\\]\\n]*\\]\\()', // link/image opening bracket
    '\\]\\([^)\\n]*\\)', // link target
    'https?://\\S+', // bare URLs
    '^\\s{0,3}(?:#{1,6}|[-*+]|\\d+\\.|>)\\s', // block markers
    '[*_~]{1,3}', // emphasis
  ].join('|'),
  'gm',
);

export function annotate(src: string): Annotation[] {
  const out: Annotation[] = [];
  let last = 0;
  for (const m of src.matchAll(MARKUP)) {
    if (m.index! > last) out.push({ text: src.slice(last, m.index) });
    const markup = m[0];
    // Keep paragraph structure for the checker.
    out.push(markup.includes('\n') ? { markup, interpretAs: '\n\n' } : { markup });
    last = m.index! + markup.length;
  }
  if (last < src.length) out.push({ text: src.slice(last) });
  return out;
}

type Match = { offset: number; length: number; message: string; shortMessage?: string; replacements?: { value: string }[]; rule?: { issueType?: string } };

export function spellcheckExtension(language: () => string): Extension {
  return linter(
    async (view) => {
      const text = view.state.doc.toString();
      if (!text.trim()) return [];
      let res: { matches?: Match[] };
      try {
        res = await api<{ matches?: Match[] }>('POST', '/api/v1/utils/spellcheck/', { language: language() || 'auto', data: { annotation: annotate(text) } });
      } catch {
        return [];
      }
      if (view.state.doc.toString() !== text) return [];
      return (res.matches || [])
        .filter((m) => m.offset + m.length <= text.length)
        .map((m): Diagnostic => {
          const word = text.slice(m.offset, m.offset + m.length);
          const actions: Action[] = (m.replacements || []).slice(0, 5).map((r) => ({
            name: r.value || '(remove)',
            apply: (v, from, to) => v.dispatch({ changes: { from, to, insert: r.value } }),
          }));
          if (m.rule?.issueType === 'misspelling' && !/\s/.test(word)) {
            actions.push({ name: 'Add to dictionary', apply: () => void api('POST', '/api/v1/utils/spellcheck/words/', { word }) });
          }
          return { from: m.offset, to: m.offset + m.length, severity: m.rule?.issueType === 'misspelling' ? 'error' : 'warning', message: m.message, actions };
        });
    },
    { delay: 1500 },
  );
}
