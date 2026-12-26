// Frontend plugin loader. Each enabled plugin with a `frontend_entry` is an ES module whose
// default export receives `{ plugin, pluginHelpers }` and registers pages:
//
//   pluginHelpers.addRoute({ scope: 'main' | 'project', route: { path, component }, menu?: { title, icon } })
//   pluginHelpers.iframeComponent({ src }) or iframeComponent(({ route }) => ({ src }))
//
// Main pages live at /plugins/<id>/<path>, project pages at /projects/<projectId>/plugins/<id>/<path>.
// iframe sources are relative to the plugin's static directory (/static/plugins/<id>/).

import { computed, defineComponent, h, reactive, ref, watch, type Component } from 'vue';
import { useTheme } from 'vuetify';
import { useRoute, type RouteLocationNormalizedLoaded, type Router } from 'vue-router';

export type PluginInfo = { id: string; name: string; frontend_entry: string | null };
export type MenuEntry = { pluginId: string; title: string; icon?: string; path: string; adminOnly?: boolean };

export const pluginMenu = reactive({ main: [] as MenuEntry[], project: [] as MenuEntry[] });

type IframeSpec = { src: string } | ((ctx: { route: RouteLocationNormalizedLoaded }) => { src: string });
type RouteSpec = {
  scope: 'main' | 'project';
  route: { path: string; component: () => Component | Promise<Component> };
  /** `adminOnly` lists the page under Administration, for superusers in superuser mode. */
  menu?: { title: string; icon?: string; adminOnly?: boolean };
};

let loaded: Promise<void> | null = null;

function iframeComponent(pluginId: string, spec: IframeSpec): Component {
  return defineComponent({
    name: 'PluginIframe',
    setup() {
      const route = useRoute();
      const src = computed(() => {
        const s = typeof spec === 'function' ? spec({ route }).src : spec.src;
        return /^(https?:)?\/\//.test(s) || s.startsWith('/') ? s : `/static/plugins/${pluginId}/${s.replace(/^\.?\//, '')}`;
      });
      // Plugin pages are same-origin: tell them the app's theme (data-theme on <html>), which
      // /static/plugin-ui/plugin-ui.css follows, and keep it in sync when the user switches.
      const theme = useTheme();
      const frame = ref<HTMLIFrameElement | null>(null);
      const applyTheme = () => {
        try {
          frame.value?.contentDocument?.documentElement.setAttribute('data-theme', theme.global.current.value.dark ? 'dark' : 'light');
        } catch {
          /* cross-origin plugin page: it keeps its own look */
        }
      };
      watch(() => theme.global.name.value, applyTheme);
      return () => h('iframe', { ref: frame, src: src.value, class: 'plugin-iframe', title: 'Plugin', referrerpolicy: 'same-origin', onLoad: applyTheme });
    },
  });
}

function helpers(router: Router, plugin: PluginInfo) {
  let n = 0;
  return {
    iframeComponent: (spec: IframeSpec) => iframeComponent(plugin.id, spec),
    addRoute(spec: RouteSpec) {
      const sub = spec.route.path.replace(/^\/+/, '');
      const name = `plugin-${plugin.id}-${n++}`;
      const component = async () => {
        const c = await spec.route.component();
        return (c as { default?: Component }).default ?? c;
      };
      if (spec.scope === 'project') {
        router.addRoute('project-layout', { path: `plugins/${plugin.id}/${sub}`, name, component });
        if (spec.menu) pluginMenu.project.push({ pluginId: plugin.id, ...spec.menu, path: `plugins/${plugin.id}/${sub}` });
      } else {
        router.addRoute({ path: `/plugins/${plugin.id}/${sub}`, name, component });
        if (spec.menu) pluginMenu.main.push({ pluginId: plugin.id, ...spec.menu, path: `/plugins/${plugin.id}/${sub}` });
      }
    },
  };
}

/** Load all plugin frontends once. A broken plugin is logged and skipped. */
export function loadPlugins(router: Router, plugins: PluginInfo[]): Promise<void> {
  loaded ??= (async () => {
    for (const plugin of plugins) {
      if (!plugin.frontend_entry) continue;
      try {
        const mod = await import(/* @vite-ignore */ plugin.frontend_entry);
        const setup = mod.default ?? mod.setup;
        if (typeof setup === 'function') await setup({ plugin, pluginHelpers: helpers(router, plugin) });
      } catch (e) {
        console.error(`plugin ${plugin.name}: frontend failed to load`, e);
      }
    }
  })();
  return loaded;
}
