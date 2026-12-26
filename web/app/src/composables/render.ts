import { ref } from 'vue';
import { api } from '@/api/client';
import type { CheckMessage } from '@/api/types';
import { useToastStore } from '@/stores/toast';

export type RenderResponse = { pdf: string | null; messages: CheckMessage[]; timings?: Record<string, number>; filename?: string | null };

/** Calls a preview endpoint and keeps the latest PDF and messages; overlapping calls are serialised. */
export function usePdfPreview() {
  const toast = useToastStore();
  const pdf = ref<string | null>(null);
  const messages = ref<CheckMessage[]>([]);
  const timings = ref<Record<string, number> | null>(null);
  const loading = ref(false);
  let queued: (() => Promise<void>) | null = null;

  async function run(url: string, body: unknown) {
    const job = async () => {
      loading.value = true;
      try {
        const res = await api<RenderResponse>('POST', url, body);
        messages.value = res.messages || [];
        timings.value = res.timings || null;
        if (res.pdf) pdf.value = res.pdf;
      } catch (e) {
        toast.error(e, 'Preview failed');
      } finally {
        loading.value = false;
        if (queued) {
          const next = queued;
          queued = null;
          await next();
        }
      }
    };
    if (loading.value) queued = job;
    else await job();
  }
  return { pdf, messages, timings, loading, run };
}
