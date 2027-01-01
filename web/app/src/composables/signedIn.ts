import { useRouter } from 'vue-router';
import { useAuthStore } from '@/stores/auth';
import { useToastStore } from '@/stores/toast';
import type { WayBack } from '@/util/wayBack';

/** What comes after a sign-in: superuser mode for whoever wanted it, and the page where they were. */
export function useSignedIn() {
  const auth = useAuthStore();
  const toast = useToastStore();
  const router = useRouter();
  return async ({ to, admin }: WayBack) => {
    await auth.finishLogin();
    if (admin && (await auth.enableAdmin())) toast.success('Superuser permissions enabled');
    await router.replace(to);
  };
}
