import { ref } from 'vue';
import { api } from '@/api/client';
import type { CheckMessage } from '@/api/types';
import { useToastStore } from '@/stores/toast';

type RenderResponse = { pdf: string | null; messages: CheckMessage[]; timings?: Record<string, number>; filename?: string | null };

/** Calls a preview endpoint and keeps the latest PDF and messages; overlapping calls are serialised. */
export function usePdfPreview() {
  const toast = useToastStore();
  const pdf = ref<string | null>(null);
  const messages = ref<CheckMessage[]>([]);
  const timings = ref<Record<string, number> | null>(null);
  const loading = ref(false);
  /** Why there is no answer from the renderer; its own messages are in `messages`. */
  const failed = ref('');
  let queued: (() => Promise<void>) | null = null;

  /** `first` is waited for before the renderer is asked. */
  async function run(url: string, body: unknown, first?: () => Promise<void>) {
    const job = async () => {
      loading.value = true;
      try {
        await first?.();
        const res = await api<RenderResponse>('POST', url, body);
        messages.value = res.messages || [];
        timings.value = res.timings || null;
        if (res.pdf) pdf.value = res.pdf;
        failed.value = '';
      } catch (e) {
        failed.value = (e as Error).message;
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
  return { pdf, messages, timings, loading, failed, run };
}
