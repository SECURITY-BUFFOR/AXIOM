import { markdownToHtml } from '../src/index';

export const render = (text: string) => markdownToHtml(text, { mode: 'render' });
export const preview = (text: string) => markdownToHtml(text, { mode: 'preview' });
export const both = (text: string) => [render(text), preview(text)];
