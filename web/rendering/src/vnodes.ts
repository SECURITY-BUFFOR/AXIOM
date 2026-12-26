import { Comment, Fragment, Text, type VNode, type VNodeArrayChildren } from 'vue';

/** True when slot output renders something visible (not only comments or whitespace). */
export function hasContent(nodes: VNodeArrayChildren | VNode | null | undefined): boolean {
  if (nodes === null || nodes === undefined || typeof nodes === 'boolean') return false;
  if (typeof nodes === 'string' || typeof nodes === 'number') return String(nodes).trim() !== '';
  if (Array.isArray(nodes)) return nodes.some((n) => hasContent(n as VNode));
  const vnode = nodes as VNode;
  if (vnode.type === Comment) return false;
  if (vnode.type === Text) return String(vnode.children ?? '').trim() !== '';
  if (vnode.type === Fragment) return hasContent(vnode.children as VNodeArrayChildren);
  return true;
}
