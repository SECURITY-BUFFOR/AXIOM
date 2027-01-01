import { createRouter, createWebHistory, type RouteRecordRaw } from 'vue-router';
import { useAuthStore } from '@/stores/auth';
import { loadPlugins, type PluginInfo } from '@/plugins/loader';

const routes: RouteRecordRaw[] = [
  { path: '/login', name: 'login', component: () => import('@/pages/Login.vue'), meta: { public: true } },
  { path: '/login/forgot-password', name: 'forgot-password', component: () => import('@/pages/ForgotPassword.vue'), meta: { public: true } },
  { path: '/login/set-password', name: 'set-password', component: () => import('@/pages/SetPassword.vue'), meta: { public: true } },
  { path: '/login/oidc/:provider/callback', name: 'oidc-callback', component: () => import('@/pages/LoginOidcCallback.vue'), meta: { public: true } },
  { path: '/login/reauth', name: 'reauth', component: () => import('@/pages/Login.vue'), meta: { public: true, reauth: true } },
  { path: '/', redirect: '/projects' },
  { path: '/projects', name: 'projects', component: () => import('@/pages/Projects.vue') },
  { path: '/projects/finished', name: 'projects-finished', component: () => import('@/pages/Projects.vue'), meta: { finished: true } },
  { path: '/projects/archived', name: 'projects-archived', component: () => import('@/pages/ArchivedProjects.vue') },
  { path: '/projects/new', name: 'project-new', component: () => import('@/pages/ProjectNew.vue') },
  {
    path: '/projects/:projectId',
    name: 'project-layout',
    component: () => import('@/pages/project/ProjectLayout.vue'),
    children: [
      { path: '', name: 'project', component: () => import('@/pages/project/ProjectSettings.vue') },
      {
        path: 'reporting',
        component: () => import('@/pages/project/Reporting.vue'),
        children: [
          { path: '', name: 'reporting', component: () => import('@/pages/project/ReportingEmpty.vue') },
          { path: 'sections/:sectionId', name: 'section', component: () => import('@/pages/project/SectionEditor.vue') },
          { path: 'findings/:findingId', name: 'finding', component: () => import('@/pages/project/FindingEditor.vue') },
        ],
      },
      { path: 'notes/:noteId?', name: 'project-notes', component: () => import('@/pages/project/ProjectNotes.vue') },
      { path: 'fieldwork/:folderId?', name: 'project-fieldwork', component: () => import('@/pages/project/Fieldwork.vue') },
      { path: 'publish', name: 'publish', component: () => import('@/pages/project/Publish.vue') },
    ],
  },
  { path: '/notes/:noteId?', name: 'personal-notes', component: () => import('@/pages/notes/PersonalNotes.vue') },
  { path: '/shared/:shareId/notes/:noteId?', name: 'shared-notes', component: () => import('@/pages/notes/SharedNotes.vue'), meta: { public: true, bare: true } },
  { path: '/shared/:shareId', redirect: (to) => ({ name: 'shared-notes', params: { shareId: String(to.params.shareId), noteId: '' } }) },
  { path: '/designs', name: 'designs', component: () => import('@/pages/Designs.vue') },
  {
    path: '/designs/:designId',
    component: () => import('@/pages/design/DesignLayout.vue'),
    children: [
      { path: '', name: 'design', component: () => import('@/pages/design/DesignGeneral.vue') },
      { path: 'reportfields', name: 'design-reportfields', component: () => import('@/pages/design/ReportFields.vue') },
      { path: 'findingfields', name: 'design-findingfields', component: () => import('@/pages/design/FindingFields.vue') },
      { path: 'pdfdesigner', name: 'design-pdfdesigner', component: () => import('@/pages/design/PdfDesigner.vue') },
    ],
  },
  { path: '/templates', name: 'templates', component: () => import('@/pages/Templates.vue') },
  { path: '/templates/:templateId', name: 'template', component: () => import('@/pages/Template.vue') },
  { path: '/users', name: 'users', component: () => import('@/pages/Users.vue') },
  { path: '/users/new', name: 'user-new', component: () => import('@/pages/UserEdit.vue') },
  { path: '/users/self', name: 'self', component: () => import('@/pages/Self.vue') },
  { path: '/users/self/security', name: 'security', component: () => import('@/pages/Security.vue') },
  { path: '/users/:userId', name: 'user', component: () => import('@/pages/UserEdit.vue') },
  { path: '/settings', name: 'settings', component: () => import('@/pages/Configuration.vue') },
  { path: '/admin/auditlog', name: 'auditlog', component: () => import('@/pages/admin/AuditLog.vue') },
  { path: '/admin/notices', name: 'notices', component: () => import('@/pages/admin/Notices.vue') },
  { path: '/admin/backup', name: 'backup', component: () => import('@/pages/admin/Backup.vue') },
  { path: '/users/self/publickeys', name: 'publickeys', component: () => import('@/pages/PublicKeys.vue') },
  { path: '/groups', name: 'groups', component: () => import('@/pages/admin/Groups.vue') },
  { path: '/admin/tasks', name: 'tasks', component: () => import('@/pages/admin/Tasks.vue') },
  { path: '/about', name: 'about', component: () => import('@/pages/About.vue') },
  { path: '/:pathMatch(.*)*', name: 'notfound', component: () => import('@/pages/NotFound.vue'), meta: { public: true } },
];

export const router = createRouter({ history: createWebHistory('/'), routes });

let pluginsReady = false;

router.beforeEach(async (to) => {
  const auth = useAuthStore();
  // Public note shares are opened by people without an account: no session check there.
  try {
    await auth.init(to.name !== 'shared-notes');
  } catch {
    auth.unreachable = true;
    return false;
  }
  // Plugin routes are added at run time; until then a plugin page resolves to "not found"
  // (a public route), so load them before deciding anything and resolve the target again.
  if (!pluginsReady && auth.loggedIn) {
    pluginsReady = true;
    await loadPlugins(router, (auth.settings?.plugins ?? []) as PluginInfo[]);
    if (to.name === 'notfound') return to.fullPath;
  }
  if (to.meta.public) return true;
  if (!auth.loggedIn) return { name: 'login', query: { redirect: to.fullPath } };
  return true;
});
