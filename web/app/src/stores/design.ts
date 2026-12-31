import { computed, nextTick, ref } from 'vue';
import { defineStore } from 'pinia';
import { api } from '@/api/client';
import type { Design } from '@/api/types';
import { useEditLock } from '@/composables/editLock';

/** The design that is open, with its edit lock. */
export const useDesignStore = defineStore('design', () => {
  const design = ref<Design | null>(null);
  /** Goes up when the design was read anew, so the forms start again from it. */
  const loads = ref(0);
  const url = (id: string) => `/api/v1/projecttypes/${id}`;
  const lock = useEditLock(design, url, show);
  let wanted = '';
  let saving: Promise<unknown> = Promise.resolve();

  function show(now: Design) {
    design.value = now;
    loads.value++;
  }

  /** The pages of the former design go first and save what was changed last there. */
  async function leave(next: string) {
    wanted = next;
    design.value = null;
    await nextTick();
    await saving;
    void lock.stop();
  }

  async function open(id: string) {
    await leave(id);
    try {
      const now = await api<Design>('GET', `${url(id)}/`);
      // Somebody went on to something else meanwhile.
      if (wanted !== id) return;
      show(now);
      await lock.start(id);
    } catch (e) {
      if (wanted === id) throw e;
    }
  }

  function save(id: string, data: Partial<Design>): Promise<Design> {
    const sent = send(id, data);
    saving = sent.catch(() => undefined);
    return sent;
  }
  async function send(id: string, data: Partial<Design>) {
    if (!(await lock.ensure())) throw new Error('Somebody else had this design meanwhile. Here is what is stored now.');
    const now = await api<Design>('PATCH', `${url(id)}/`, data);
    if (wanted === id) design.value = now;
    return now;
  }

  return { design, loads, open, save, close: () => leave(''), readonly: lock.readonly, refused: computed(() => lock.refused.value) };
});
