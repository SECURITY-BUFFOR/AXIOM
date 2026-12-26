import { describe, expect, it } from 'vitest';
import { markdownToHtml } from '../src/index';
import { both, preview, render } from './helpers';

describe('base dialect (CommonMark + GitHub extensions)', () => {
  it('renders CommonMark blocks and inlines', () => {
    expect(render('# Head\n\nSome *em* and **strong**.')).toBe('<h1>Head</h1>\n<p>Some <em>em</em> and <strong>strong</strong>.</p>\n');
  });

  it('renders tables, strikethrough and autolinks', () => {
    for (const html of both('| a | b |\n|---|--:|\n| 1 | 2 |\n\n~~gone~~ https://example.org www.example.net me@example.com')) {
      expect(html).toContain('<table>');
      expect(html).toContain('<th>a</th>');
      expect(html).toContain('<td style="text-align:right">2</td>');
      expect(html).toContain('<s>gone</s>');
      expect(html).toContain('<a href="https://example.org">https://example.org</a>');
      expect(html).toContain('<a href="http://www.example.net">www.example.net</a>');
      expect(html).toContain('<a href="mailto:me@example.com">me@example.com</a>');
    }
  });

  it('does not link bare host names', () => {
    expect(render('see example.com or report.pdf')).toBe('<p>see example.com or report.pdf</p>\n');
  });

  it('passes raw HTML through in both modes', () => {
    for (const html of both('<div class="box">x</div>\n\nA <b>bold</b> word')) {
      expect(html).toContain('<div class="box">x</div>');
      expect(html).toContain('<b>bold</b>');
    }
  });

  it('accepts empty and missing input', () => {
    expect(render('')).toBe('');
    expect(markdownToHtml(undefined as unknown as string, { mode: 'preview' })).toBe('');
  });

  it('keeps conversions independent of each other', () => {
    preview('a[^1]\n\n[^1]: one');
    expect(preview('b')).toBe('<p>b</p>\n');
  });
});
