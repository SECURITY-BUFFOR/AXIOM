// Type aliases for the markdown-it classes the extensions work with.
import type { MarkdownItOptions } from 'markdown-it';

export type { Env, Renderer, StateBlock, StateCore, StateInline, Token } from 'markdown-it';
export type Options = Required<MarkdownItOptions>;
