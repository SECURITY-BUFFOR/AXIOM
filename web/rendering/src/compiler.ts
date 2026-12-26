// Template compilation: Vue's DOM compiler with AXIOM's adjustments.
//
// * `<script>` and `<style>` elements stay in the output (the parser keeps their text literal).
// * Unknown tags (for example `<footnote>`) are plain elements, not unresolved components.
// * Body forms of `<markdown>`, `<mermaid-diagram>` and `<math-latex>` take the raw source text of
//   the element body (common indentation removed) as their `text` prop.
// * `<markdown>` receives the template-local variables of enclosing `v-for` and `v-slot`, so
//   expressions inside markdown text can use them.
// * `<comma-and-join>` receives the names of its named slots in source order.
//
// The generated render function uses `with (_ctx)`; `scope.ts` supplies the `_ctx` object.
import {
  baseCompile,
  createSimpleExpression,
  DOMDirectiveTransforms,
  DOMNodeTransforms,
  generateCodeFrame,
  parserOptions,
  type AttributeNode,
  type CompilerError,
  type DirectiveNode,
  type ElementNode,
  type NodeTransform,
  type ParentNode,
  type RootNode,
  type TemplateChildNode,
} from '@vue/compiler-dom';
import * as VueRuntime from 'vue';

// Node and element type numbers of the Vue compiler AST (stable public values).
const ELEMENT = 1;
const ATTRIBUTE = 6;
const DIRECTIVE = 7;
const FOR = 11;
const COMPONENT_TAG = 1;
const TEXT = 2;

/** Global components of the runtime (kebab-case names). */
export const COMPONENT_NAMES = new Set([
  'markdown',
  'pagebreak',
  'table-of-contents',
  'list-of-figures',
  'list-of-tables',
  'ref',
  'chart',
  'mermaid-diagram',
  'qrcode',
  'math-latex',
  'comma-and-join',
]);
const BUILTIN_NAMES = new Set([
  'component',
  'slot',
  'template',
  'teleport',
  'suspense',
  'keep-alive',
  'transition',
  'transition-group',
]);
const BODY_TEXT_COMPONENTS = new Set(['markdown', 'mermaid-diagram', 'math-latex']);

/** `MyTag`, `myTag` and `my-tag` all become `my-tag`. */
export function kebabTag(tag: string): string {
  return tag
    .replace(/([a-z0-9])([A-Z])/g, '$1-$2')
    .replace(/^-/, '')
    .toLowerCase();
}

function isCustomElement(tag: string): boolean {
  const name = kebabTag(tag);
  if (COMPONENT_NAMES.has(name) || BUILTIN_NAMES.has(name)) return false;
  return !parserOptions.isNativeTag?.(tag);
}

/** Removes leading and trailing blank lines and the common indentation of the other lines. */
export function dedent(text: string): string {
  const lines = text.replace(/\r\n?/g, '\n').split('\n');
  while (lines.length && !lines[0].trim()) lines.shift();
  while (lines.length && !lines[lines.length - 1].trim()) lines.pop();
  let indent = Infinity;
  for (const line of lines) {
    if (!line.trim()) continue;
    indent = Math.min(indent, line.length - line.trimStart().length);
  }
  if (!Number.isFinite(indent) || indent === 0) return lines.join('\n');
  return lines.map((line) => line.slice(Math.min(indent, line.length - line.trimStart().length))).join('\n');
}

function hasProp(node: ElementNode, name: string): boolean {
  return node.props.some((p) =>
    p.type === ATTRIBUTE
      ? kebabTag(p.name) === name
      : p.name === 'bind' && p.arg?.type === 4 && p.arg.isStatic && kebabTag(p.arg.content) === name,
  );
}

function isSpace(ch: string | undefined): boolean {
  return ch === ' ' || ch === '\t' || ch === '\n' || ch === '\r';
}

/** Raw source between the start and end tag of an element with children. */
function innerSource(node: ElementNode, source: string): string {
  const first = node.children[0];
  const last = node.children[node.children.length - 1];
  let start = first.loc.start.offset;
  let end = last.loc.end.offset;
  // Leading and trailing whitespace-only text nodes are dropped by the parser; take them back.
  while (start > node.loc.start.offset && isSpace(source[start - 1])) start--;
  while (end < node.loc.end.offset && isSpace(source[end])) end++;
  return source.slice(start, end);
}

function bodyToTextProp(node: ElementNode, source: string): void {
  if (!node.children.length || hasProp(node, 'text')) return;
  const text = dedent(innerSource(node, source));
  node.children = [];
  const attr: AttributeNode = {
    type: ATTRIBUTE,
    name: 'text',
    nameLoc: node.loc,
    value: { type: TEXT, content: text, loc: node.loc },
    loc: node.loc,
  } as AttributeNode;
  node.props.push(attr);
}

function bindProp(node: ElementNode, name: string, expression: string): void {
  const dir = {
    type: DIRECTIVE,
    name: 'bind',
    rawName: `:${name}`,
    arg: createSimpleExpression(name, true, node.loc),
    exp: createSimpleExpression(expression, false, node.loc),
    modifiers: [],
    loc: node.loc,
  } as unknown as DirectiveNode;
  node.props.push(dir);
}

const IDENTIFIER = /[A-Za-z_$][\w$]*/g;
const RESERVED = new Set(['true', 'false', 'null', 'undefined', 'this', 'in', 'of', 'new', 'typeof', 'void']);

/** Names bound by a destructuring pattern or a plain identifier (`item`, `{ a, b: c }`, `[x, y]`). */
function patternNames(pattern: string): string[] {
  const names: string[] = [];
  const cleaned = pattern.replace(/(['"`])(?:\\.|(?!\1).)*\1/g, '');
  for (const m of cleaned.matchAll(IDENTIFIER)) {
    const after = cleaned.slice((m.index ?? 0) + m[0].length).trimStart();
    const before = cleaned.slice(0, m.index ?? 0).trimEnd();
    if (after.startsWith(':')) continue; // property key of a renaming pattern
    if (before.endsWith('=') || before.endsWith('.')) continue; // default value or member access
    if (RESERVED.has(m[0]) || /^\d/.test(m[0])) continue;
    names.push(m[0]);
  }
  return names;
}

/** Template-local names visible at the current node (v-for aliases, v-slot props). */
function localNames(stack: (ParentNode | TemplateChildNode)[]): string[] {
  const names: string[] = [];
  for (const n of stack) {
    if (n.type === FOR) {
      for (const alias of [n.valueAlias, n.keyAlias, n.objectIndexAlias]) {
        if (alias && alias.type === 4) names.push(...patternNames(alias.content));
      }
    } else if (n.type === ELEMENT) {
      for (const p of n.props) {
        if (p.type === DIRECTIVE && p.name === 'slot' && p.exp && p.exp.type === 4) {
          names.push(...patternNames(p.exp.content));
        }
      }
    }
  }
  return [...new Set(names)];
}

function slotOrder(node: ElementNode): string[] {
  const names: string[] = [];
  for (const child of node.children) {
    if (child.type !== ELEMENT || child.tag !== 'template') continue;
    for (const p of child.props) {
      if (p.type === DIRECTIVE && p.name === 'slot' && p.arg?.type === 4 && p.arg.isStatic) names.push(p.arg.content);
    }
  }
  return names;
}

function axiomTransform(source: string): NodeTransform {
  const stack: (ParentNode | TemplateChildNode)[] = [];
  return (node) => {
    if (node.type === ELEMENT && node.tagType === COMPONENT_TAG) {
      const name = kebabTag(node.tag);
      if (BODY_TEXT_COMPONENTS.has(name)) bodyToTextProp(node, source);
      if (name === 'markdown' && !hasProp(node, 'axiom-local-scope')) {
        const names = localNames(stack);
        if (names.length) bindProp(node, 'axiomLocalScope', `{ ${names.join(', ')} }`);
      }
      if (name === 'comma-and-join') {
        const order = slotOrder(node);
        if (order.length) bindProp(node, 'axiomSlotOrder', JSON.stringify(order));
      }
    }
    stack.push(node as ParentNode | TemplateChildNode);
    return () => {
      stack.pop();
    };
  };
}

export type CompiledRender = (this: unknown, ctx: unknown, cache: unknown[]) => VueRuntime.VNode;

export interface CompileProblem {
  message: string;
  /** Code frame of the failing part, when known. */
  frame: string | null;
  line?: number;
  column?: number;
}

export interface CompileResult {
  render: CompiledRender | null;
  errors: CompileProblem[];
  warnings: CompileProblem[];
}

function problem(err: CompilerError | SyntaxError, source: string): CompileProblem {
  const loc = (err as CompilerError).loc;
  if (!loc) return { message: err.message, frame: null };
  return {
    message: err.message,
    frame: generateCodeFrame(source, loc.start.offset, loc.end.offset),
    line: loc.start.line,
    column: loc.start.column,
  };
}

/** Compiles a template (or a markdown fragment) to a render function. */
export function compileTemplate(source: string): CompileResult {
  const errors: CompileProblem[] = [];
  const warnings: CompileProblem[] = [];
  let code: string;
  try {
    const result = baseCompile(source, {
      ...parserOptions,
      mode: 'function',
      whitespace: 'preserve',
      comments: false,
      hoistStatic: true,
      isCustomElement,
      nodeTransforms: [axiomTransform(source), ...DOMNodeTransforms],
      directiveTransforms: { ...DOMDirectiveTransforms },
      transformHoist: null,
      onError: (err) => errors.push(problem(err, source)),
      onWarn: (warn) => warnings.push(problem(warn, source)),
    } as Parameters<typeof baseCompile>[1]);
    code = result.code;
  } catch (err) {
    errors.push(problem(err as CompilerError, source));
    return { render: null, errors, warnings };
  }
  if (errors.length) {
    const position = (p: CompileProblem) => (p.line ?? Number.MAX_SAFE_INTEGER) * 1e6 + (p.column ?? 0);
    errors.sort((a, b) => position(a) - position(b));
    return { render: null, errors, warnings };
  }
  try {
    const render = new Function('Vue', code)(VueRuntime) as CompiledRender;
    return { render, errors, warnings };
  } catch (err) {
    errors.push({ message: `Invalid template code: ${(err as Error).message}`, frame: null });
    return { render: null, errors, warnings };
  }
}

const fragmentCache = new Map<string, CompileResult>();

/** Like `compileTemplate`, cached by source (markdown output repeats a lot in reports). */
export function compileFragment(source: string): CompileResult {
  let result = fragmentCache.get(source);
  if (!result) {
    result = compileTemplate(source);
    fragmentCache.set(source, result);
  }
  return result;
}

export type { RootNode };
