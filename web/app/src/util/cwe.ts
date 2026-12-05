// CWE catalogue for the CWE field picker, loaded once.
import { ref } from 'vue';
import { api } from '@/api/client';

export type CweItem = { value: string; title: string };
export const cweItems = ref<CweItem[]>([]);
let loading: Promise<void> | null = null;

export function loadCwes(): Promise<void> {
  loading ??= api<{ id: number; name: string }[]>('GET', '/api/v1/utils/cwes/')
    .then((list) => {
      cweItems.value = list.map((c) => ({ value: `CWE-${c.id}`, title: `CWE-${c.id}: ${c.name}` }));
    })
    .catch(() => {
      loading = null;
    });
  return loading;
}
