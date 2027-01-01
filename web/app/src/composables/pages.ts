import { ref, type Ref } from 'vue';
import { api, qs, type Page } from '@/api/client';
import { useToastStore } from '@/stores/toast';

type Params = Record<string, string | string[] | boolean | undefined>;

/** A list that comes in pages, and more of it on demand. */
export function usePages<T>(url: () => string, params: () => Params) {
  const toast = useToastStore();
  const items = ref([]) as Ref<T[]>;
  const next = ref<string | null>(null);
  const loading = ref(true);
  const loadingMore = ref(false);
  /** The list could not be read: an empty one says nothing then. */
  const failed = ref(false);
  let turn = 0;

  /** An answer to what was asked before must not replace, or be added to, the newest one. */
  async function read(from: string, take: (page: Page<T>) => void) {
    const mine = ++turn;
    try {
      const page = await api<Page<T>>('GET', from);
      if (mine !== turn) return;
      take(page);
      next.value = page.next;
      failed.value = false;
    } catch (e) {
      if (mine !== turn) return;
      failed.value = true;
      toast.error(e);
    } finally {
      if (mine === turn) loading.value = loadingMore.value = false;
    }
  }
  async function reload() {
    loading.value = true;
    loadingMore.value = false;
    await read(url() + qs(params()), (page) => (items.value = page.results));
  }
  async function loadMore() {
    if (!next.value || loading.value) return;
    loadingMore.value = true;
    await read(next.value.replace(/^https?:\/\/[^/]+/, ''), (page) => items.value.push(...page.results));
  }
  return { items, next, loading, loadingMore, failed, reload, loadMore };
}
