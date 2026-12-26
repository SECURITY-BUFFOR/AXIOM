// branding: the administration page "Branding" (name, logo, icon, login message, colours).
export default function (options) {
  const { addRoute, iframeComponent } = options.pluginHelpers;
  addRoute({
    scope: 'main',
    route: { path: 'branding', component: () => iframeComponent({ src: 'index.html' }) },
    menu: { title: 'Branding', icon: 'mdi-palette-outline', adminOnly: true },
  });
}
