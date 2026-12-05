import { markdownToHtml, type MarkdownOptions } from '../src/index';

export const render = (text: string) => markdownToHtml(text, { mode: 'render' });
export const preview = (text: string, extra: Partial<MarkdownOptions> = {}) => markdownToHtml(text, { mode: 'preview', ...extra });
export const both = (text: string) => [render(text), preview(text)];
