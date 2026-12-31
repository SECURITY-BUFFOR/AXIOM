import { defineStore } from 'pinia';
import { api, ApiError } from '@/api/client';
import type { ApiSettings, LoginResponse, User } from '@/api/types';

export const useAuthStore = defineStore('auth', {
  state: () => ({
    user: null as User | null,
    settings: null as ApiSettings | null,
    loaded: false,
    /** The session has ended, and the page is still open. */
    ended: false,
  }),
  getters: {
    loggedIn: (s) => !!s.user,
    isAdmin: (s) => s.user?.scope.includes('admin') ?? false,
    can(s) {
      const scope = s.user?.scope ?? [];
      const perm = s.settings?.permissions ?? {};
      const guest = s.user?.is_guest ?? false;
      const projectAdmin = scope.includes('project_admin');
      return {
        admin: scope.includes('admin'),
        superuser: s.user?.is_superuser ?? false,
        designer: scope.includes('designer'),
        templateEditor: scope.includes('template_editor'),
        userManager: scope.includes('user_manager'),
        privateDesigns: s.settings?.features.private_designs ?? false,
        createProjects: !!s.user && (!guest || projectAdmin || !!perm.guest_users_can_create_projects),
        importProjects: !!s.user && (!guest || projectAdmin || !!perm.guest_users_can_import_projects),
        deleteProjects: !!s.user && (!guest || projectAdmin || !!perm.guest_users_can_delete_projects),
        updateProjectSettings: !!s.user && (!guest || projectAdmin || !!perm.guest_users_can_update_project_settings),
        editProjects: !!s.user && (!guest || projectAdmin || !!perm.guest_users_can_edit_projects),
      };
    },
  },
  actions: {
    async fetchSettings() {
      this.settings = await api<ApiSettings>('GET', '/api/public/utils/settings/');
    },
    async refresh() {
      this.user = await api<User>('GET', '/api/v1/pentestusers/self/');
    },
    async fetchUser() {
      try {
        await this.refresh();
      } catch {
        this.user = null;
      }
      return this.user;
    },
    /**
     * Load the session user and the public settings once. Pages for anonymous visitors (public
     * note shares) pass `withUser = false`: they only need the settings, and asking for the
     * session user there would only produce a 401 in the browser console.
     */
    async init(withUser = true) {
      if (this.loaded) return;
      if (!withUser) {
        if (!this.settings) await this.fetchSettings();
        return;
      }
      await this.fetchUser();
      await this.fetchSettings();
      this.loaded = true;
    },
    async login(username: string, password: string) {
      return api<LoginResponse>('POST', '/api/v1/auth/login/', { username, password });
    },
    async loginCode(id: string, code: string) {
      return api<LoginResponse>('POST', '/api/v1/auth/login/code/', { id, code });
    },
    async loginChangePassword(password: string) {
      return api<LoginResponse>('POST', '/api/v1/auth/login/change-password/', { password });
    },
    async finishLogin() {
      this.ended = false;
      await this.fetchUser();
      await this.fetchSettings();
    },
    async logout() {
      try {
        await api('POST', '/api/v1/auth/logout/', {});
      } catch {
        // ignore
      }
      this.user = null;
      await this.fetchSettings();
    },
    /** Enable superuser permissions. Returns false when a re-authentication is required. */
    async enableAdmin(): Promise<boolean> {
      try {
        this.user = await api<User>('POST', '/api/v1/pentestusers/self/admin/enable/', {});
        return true;
      } catch (e) {
        if (e instanceof ApiError && e.code === 'reauth-required') return false;
        throw e;
      }
    },
    async disableAdmin() {
      this.user = await api<User>('POST', '/api/v1/pentestusers/self/admin/disable/', {});
    },
  },
});
