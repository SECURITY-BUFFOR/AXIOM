import { onBeforeUnmount, ref, watch, type Ref } from 'vue';
import { isEqual, cloneDeep } from 'lodash-es';
import { useToastStore } from '@/stores/toast';
import { askBeforeClosing } from './unsaved';

export type SaveState = 'idle' | 'dirty' | 'saving' | 'saved' | 'error';

/**
 * Debounced autosave. `data` is the editable object; `save` persists it and returns the server copy.
 * `changed` has only what is not stored yet: whoever sends the rest, too, takes back what others
 * changed meanwhile.
 * Changes made while a save is in flight trigger another save afterwards. `flush` saves at once and
 * resolves when nothing is on its way.
 */
export function useAutoSave<T extends object>(data: Ref<T | null>, save: (value: T, changed: Partial<T>) => Promise<T | void>, opts: { delay?: number; readonly?: Ref<boolean> } = {}) {
  const toast = useToastStore();
  const state = ref<SaveState>('idle');
  const delay = opts.delay ?? 1000;
  let last: T | null = null;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let running: Promise<void> | null = null;
  /** The server gets something else than `last` at the moment. */
  let sending = false;
  let again = false;

  function markClean() {
    last = data.value ? cloneDeep(data.value) : null;
  }

  const isOpen = () => !!data.value && !!last && !isEqual(data.value, last);

  function flush(): Promise<void> {
    if (timer) clearTimeout(timer);
    timer = null;
    if (running) {
      again = true;
      return running;
    }
    if (isOpen() && !opts.readonly?.value) return (running = run());
    // Taken back before it was sent.
    if (state.value === 'dirty') state.value = 'saved';
    return Promise.resolve();
  }
  async function run() {
    do {
      again = false;
      await send(data.value!);
    } while (again && isOpen());
    running = null;
  }
  async function send(now: T) {
    state.value = 'saving';
    const snapshot = cloneDeep(now);
    const changed = Object.fromEntries(Object.entries(snapshot).filter(([key, value]) => !isEqual(value, last?.[key as keyof T]))) as Partial<T>;
    sending = true;
    try {
      const result = await save(snapshot, changed);
      last = cloneDeep(snapshot);
      if (result && data.value && isEqual(data.value, snapshot)) {
        // Adopt server-side values (timestamps etc.) without triggering another save.
        Object.assign(data.value as object, result as object);
        last = cloneDeep(data.value);
      }
      state.value = isOpen() ? 'dirty' : 'saved';
    } catch (e) {
      state.value = 'error';
      toast.error(e, 'Saving failed');
    } finally {
      sending = false;
    }
  }

  // Data that is there already is the saved state; otherwise the first change would be taken for it.
  markClean();
  watch(
    data,
    (v) => {
      if (!v) return;
      if (!last) {
        markClean();
        return;
      }
      if (opts.readonly?.value) return;
      if (!sending && isEqual(v, last)) return;
      state.value = 'dirty';
      if (timer) clearTimeout(timer);
      timer = setTimeout(() => void flush(), delay);
    },
    { deep: true },
  );

  /** Whether somebody changed something that is not stored yet. */
  const isUnsaved = () => state.value === 'saving' || (isOpen() && !opts.readonly?.value);
  const closed = askBeforeClosing(isUnsaved);
  onBeforeUnmount(() => {
    void flush();
    closed();
  });

  return { state, flush, markClean, isUnsaved };
}
