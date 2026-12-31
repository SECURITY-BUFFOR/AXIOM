import { useToastStore } from '@/stores/toast';

/** Copies a text, and says so. `what` it is, for whoever has to do it by hand. */
export function useCopy(what: string) {
  const toast = useToastStore();
  return async (text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      toast.success('Copied');
    } catch {
      // Browsers allow it only over HTTPS.
      toast.push(`The browser does not allow copying here. Select the ${what} and copy it.`, 'warning');
    }
  };
}
