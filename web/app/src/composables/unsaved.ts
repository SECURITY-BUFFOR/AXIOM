import { onBeforeUnmount } from 'vue';
import { onBeforeRouteLeave, onBeforeRouteUpdate, type RouteLocationNormalized } from 'vue-router';
import type { CollabSession } from '@/collab/session';

const checks = new Set<() => boolean>();

/** The browser asks before the tab is closed or loaded again while `isUnsaved` says yes. Returns what ends that. */
export function askBeforeClosing(isUnsaved: () => boolean): () => void {
  checks.add(isUnsaved);
  return () => void checks.delete(isUnsaved);
}
window.addEventListener('beforeunload', (e) => {
  if ([...checks].some((isUnsaved) => isUnsaved())) e.preventDefault();
});

/**
 * Nobody closes or leaves a page before everything is stored; when `settle` cannot store it they
 * are asked. `stays` says that a new address shows the same thing.
 */
export function useLeaveGuard({ isUnsaved, settle }: { isUnsaved: () => boolean; settle: () => Promise<unknown> }, stays = (_to: RouteLocationNormalized, _from: RouteLocationNormalized) => false) {
  async function mayLeave() {
    if (isUnsaved()) await settle().catch(() => undefined);
    return !isUnsaved() || window.confirm('Your last changes are not saved yet. They are lost if you go on.');
  }
  onBeforeUnmount(askBeforeClosing(isUnsaved));
  onBeforeRouteLeave(mayLeave);
  onBeforeRouteUpdate((to, from) => stays(to, from) || mayLeave());
}

/** The same for the page of a live session, which belongs to `param` of the address. */
export function useSessionGuard<T extends object>(session: CollabSession<T>, param?: string) {
  const { state } = session;
  useLeaveGuard({ isUnsaved: () => state.pending > 0, settle: async () => (state.connection === 'offline' ? undefined : session.settle(3000)) }, (to, from) => !param || to.params[param] === from.params[param]);
}
