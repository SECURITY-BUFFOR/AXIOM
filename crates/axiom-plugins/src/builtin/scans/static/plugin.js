// scanimport: adds an "Import scan" page to every project.
export default function (options) {
  const { addRoute, iframeComponent } = options.pluginHelpers;
  addRoute({
    scope: 'project',
    route: { path: '', component: () => iframeComponent(({ route }) => ({ src: `index.html?projectId=${route.params.projectId}` })) },
    menu: { title: 'Import scan', icon: 'mdi-radar' },
  });
}
