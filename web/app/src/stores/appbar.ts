import { onBeforeUnmount, reactive, watchEffect } from 'vue';
import type { RouteLocationRaw } from 'vue-router';

export type Crumb = { title: string; to?: RouteLocationRaw };

/** Breadcrumbs set by the current page; the top bar falls back to the route's title. */
export const appBar = reactive({ crumbs: null as Crumb[] | null });

/** Show `crumbs()` in the top bar while the calling component is mounted. */
export function useBreadcrumbs(crumbs: () => Crumb[] | null) {
  const stop = watchEffect(() => {
    appBar.crumbs = crumbs();
  });
  onBeforeUnmount(() => {
    stop();
    appBar.crumbs = null;
  });
}
