import { computed, ref, type Ref } from 'vue';
import { api, ApiError } from '@/api/client';
import type { LockInfo } from '@/api/types';

type Locked = { id: string; updated: string; lock_info?: LockInfo };

const RENEW_MS = 30_000;
/** The server gives a lock away that was not renewed for 90 seconds. */
const SURE_MS = 60_000;

/**
 * The edit lock of what is open in `item` (a design or template): asked for when it opens and every
 * 30 seconds after that, so whoever waits for it gets it. `reload` gets the present state when
 * somebody else may have changed it since it was loaded.
 */
export function useEditLock<T extends Locked>(item: Ref<T | null>, url: (id: string) => string, reload: (now: T) => void) {
  /** Id of what is open, and when the lock that we have was made. */
  let open = '';
  let made = '';
  let renewed = 0;
  let timer: ReturnType<typeof setInterval> | undefined;
  /** Why nothing can be changed: what the server says about a lock of somebody else, or missing rights. */
  const refused = ref<{ locked: boolean; message: string } | null>(null);
  const held = ref(false);

  async function renew() {
    const id = open;
    if (!id) return;
    try {
      const now = await api<T>('POST', `${url(id)}/lock/`, {});
      if (id !== open) {
        // Somebody left before the lock was there.
        void release(id);
        return;
      }
      // A lock that is not the one we had: somebody else can have been here in between.
      const again = made !== now.lock_info?.created;
      made = now.lock_info?.created ?? '';
      renewed = Date.now();
      held.value = true;
      refused.value = null;
      if (again && item.value?.updated !== now.updated) reload(now);
    } catch (e) {
      if (id !== open || !(e instanceof ApiError) || e.status !== 403) return;
      made = '';
      held.value = false;
      refused.value = { locked: e.code === 'locked', message: e.messages.join(' ') };
    }
  }

  const release = (id: string) => api('POST', `${url(id)}/unlock/`, {}).catch(() => undefined);

  function start(id: string) {
    void stop();
    open = id;
    timer = setInterval(renew, RENEW_MS);
    return renew();
  }

  async function stop() {
    clearInterval(timer);
    const id = open;
    const ours = held.value;
    open = made = '';
    held.value = false;
    refused.value = null;
    if (id && ours) await release(id);
  }

  /** Before something is saved: after a pause (a laptop that slept) the lock may be gone. False when nothing may be saved. */
  async function ensure(): Promise<boolean> {
    if (Date.now() - renewed < SURE_MS) return true;
    const before = item.value?.updated;
    await renew();
    return held.value && item.value?.updated === before;
  }

  return { refused, readonly: computed(() => !held.value), start, stop, ensure };
}
