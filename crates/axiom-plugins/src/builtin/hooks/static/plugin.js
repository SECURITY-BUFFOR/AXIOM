// hooks: the administration page "Webhooks" (endpoints, test delivery, delivery log).
export default function (options) {
  const { addRoute, iframeComponent } = options.pluginHelpers;
  addRoute({
    scope: 'main',
    route: { path: 'webhooks', component: () => iframeComponent({ src: 'index.html' }) },
    menu: { title: 'Webhooks', icon: 'mdi-webhook', adminOnly: true },
  });
}
