// mdexport: adds a "Markdown export" page to every project.
export default function (options) {
  const { addRoute, iframeComponent } = options.pluginHelpers;
  addRoute({
    scope: 'project',
    route: { path: '', component: () => iframeComponent(({ route }) => ({ src: `index.html?projectId=${route.params.projectId}` })) },
    menu: { title: 'Markdown export', icon: 'mdi-language-markdown-outline' },
  });
}
