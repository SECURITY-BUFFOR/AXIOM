import { useRoute, useRouter } from 'vue-router';
import { ApiError } from '@/api/client';
import { useToastStore } from '@/stores/toast';

/**
 * Runs a request that may need a recent sign-in. When the server asks for one, opens the page that
 * confirms the identity (it comes back to the current page afterwards); other errors are shown.
 * Resolves to `undefined` when the request did not succeed.
 */
export function useReauth() {
  const route = useRoute();
  const router = useRouter();
  const toast = useToastStore();
  return async function guarded<T>(fn: () => Promise<T>, beforeLeaving?: () => void): Promise<T | undefined> {
    try {
      return await fn();
    } catch (e) {
      if (e instanceof ApiError && e.code === 'reauth-required') {
        beforeLeaving?.();
        await router.push({ name: 'reauth', query: { redirect: route.fullPath } });
      } else {
        toast.error(e);
      }
      return undefined;
    }
  };
}
