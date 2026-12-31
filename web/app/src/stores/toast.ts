import { defineStore } from 'pinia';
import { ApiError } from '@/api/client';

export type Toast = { id: number; text: string; color: 'success' | 'error' | 'warning' | 'info'; timeout: number };

let counter = 0;

export const useToastStore = defineStore('toast', {
  state: () => ({ queue: [] as Toast[] }),
  actions: {
    push(text: string, color: Toast['color'] = 'info', timeout = 4000) {
      this.queue.push({ id: ++counter, text, color, timeout });
    },
    success(text: string) {
      this.push(text, 'success', 2500);
    },
    error(err: unknown, fallback = 'Request failed') {
      // `SignedOut` says it, with the way back in.
      if (err instanceof ApiError && err.code === 'not_authenticated') return;
      const text = err instanceof ApiError ? err.messages.join('\n') : err instanceof Error ? err.message : fallback;
      this.push(text || fallback, 'error', 6000);
    },
    dismiss(id: number) {
      this.queue = this.queue.filter((t) => t.id !== id);
    },
  },
});
