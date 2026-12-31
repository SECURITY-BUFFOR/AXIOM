import { computed, ref, watch, type Ref } from 'vue';
import { cloneDeep } from 'lodash-es';
import type { Design } from '@/api/types';
import { useDesignStore } from '@/stores/design';
import { useAutoSave } from './autosave';

/** A part of the open design as a form that saves itself. */
export function useDesignForm<K extends keyof Design>(keys: K[], delay?: number) {
  const store = useDesignStore();
  const form = ref(null) as Ref<Pick<Design, K> | null>;
  const pick = (d: Design) => cloneDeep(Object.fromEntries(keys.map((k) => [k, d[k]]))) as Pick<Design, K>;
  /** Whose data the form has: while somebody leaves, another design is open already. */
  let shown = '';
  const save = useAutoSave(form, async (_, changed) => pick(await store.save(shown, changed as Partial<Design>)), { delay, readonly: computed(() => store.readonly) });
  watch(
    () => store.loads,
    () => {
      if (!store.design) return;
      shown = store.design.id;
      form.value = pick(store.design);
      save.markClean();
    },
    { immediate: true },
  );
  return { form, save };
}
