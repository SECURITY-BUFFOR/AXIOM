import { defineStore } from 'pinia';
import { api } from '@/api/client';
import type { Design } from '@/api/types';

export const useDesignStore = defineStore('design', {
  state: () => ({ design: null as Design | null, lockTimer: null as ReturnType<typeof setInterval> | null }),
  getters: {
    locked(s): boolean {
      return !!s.design?.lock_info;
    },
  },
  actions: {
    async load(id: string, force = false) {
      if (!force && this.design?.id === id) return;
      this.design = await api<Design>('GET', `/api/v1/projecttypes/${id}/`);
    },
    async save(data: Partial<Design>) {
      this.design = await api<Design>('PATCH', `/api/v1/projecttypes/${this.design!.id}/`, data);
      return this.design;
    },
    async lock() {
      if (!this.design) return;
      try {
        await api('POST', `/api/v1/projecttypes/${this.design.id}/lock/`, {});
      } catch {
        // locked by someone else; the next load shows it
      }
      if (!this.lockTimer) this.lockTimer = setInterval(() => void this.lock(), 30_000);
    },
    async unlock() {
      if (this.lockTimer) clearInterval(this.lockTimer);
      this.lockTimer = null;
      if (this.design) {
        try {
          await api('POST', `/api/v1/projecttypes/${this.design.id}/unlock/`, {});
        } catch {
          // ignore
        }
      }
    },
    clear() {
      this.design = null;
    },
  },
});
