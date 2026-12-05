// Frontend entry: registers a page in the main menu and one per project.
export default function (options) {
  const { addRoute, iframeComponent } = options.pluginHelpers;
  addRoute({
    scope: 'main',
    route: { path: 'demo', component: () => iframeComponent({ src: 'index.html' }) },
    menu: { title: 'Demo Plugin', icon: 'mdi-puzzle-outline' },
  });
  addRoute({
    scope: 'project',
    route: { path: '', component: () => iframeComponent(({ route }) => ({ src: `index.html?projectId=${route.params.projectId}` })) },
    menu: { title: 'Demo' },
  });
}
