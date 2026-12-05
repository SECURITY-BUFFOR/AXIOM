import { onBeforeUnmount, ref, watch, type Ref } from 'vue';
import { isEqual, cloneDeep } from 'lodash-es';
import { useToastStore } from '@/stores/toast';

export type SaveState = 'idle' | 'dirty' | 'saving' | 'saved' | 'error';

/**
 * Debounced autosave. `data` is the editable object; `save` persists it and returns the server copy.
 * Changes made while a save is in flight trigger another save afterwards.
 */
export function useAutoSave<T extends object>(data: Ref<T | null>, save: (value: T) => Promise<T | void>, opts: { delay?: number; readonly?: Ref<boolean> } = {}) {
  const toast = useToastStore();
  const state = ref<SaveState>('idle');
  const delay = opts.delay ?? 1000;
  let last: T | null = null;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let inflight = false;
  let again = false;

  function markClean() {
    last = data.value ? cloneDeep(data.value) : null;
  }

  async function flush() {
    if (timer) {
      clearTimeout(timer);
      timer = null;
    }
    if (!data.value || !last || isEqual(data.value, last)) return;
    if (inflight) {
      again = true;
      return;
    }
    inflight = true;
    state.value = 'saving';
    const snapshot = cloneDeep(data.value);
    try {
      const result = await save(snapshot);
      last = cloneDeep(snapshot);
      if (result && data.value && isEqual(data.value, snapshot)) {
        // Adopt server-side values (timestamps etc.) without triggering another save.
        Object.assign(data.value as object, result as object);
        last = cloneDeep(data.value);
      }
      state.value = 'saved';
    } catch (e) {
      state.value = 'error';
      toast.error(e, 'Saving failed');
    } finally {
      inflight = false;
      if (again) {
        again = false;
        void flush();
      }
    }
  }

  watch(
    data,
    (v) => {
      if (!v) return;
      if (!last) {
        markClean();
        return;
      }
      if (opts.readonly?.value) return;
      if (isEqual(v, last)) return;
      state.value = 'dirty';
      if (timer) clearTimeout(timer);
      timer = setTimeout(() => void flush(), delay);
    },
    { deep: true },
  );

  onBeforeUnmount(() => {
    void flush();
  });

  return { state, flush, markClean };
}
