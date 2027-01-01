import { defineStore } from 'pinia';
import { api } from '@/api/client';
import type { Design, Finding, Project } from '@/api/types';

/** Goes up with everything that makes an answer that is still on its way an old one. */
let turn = 0;

/** Current project with its design; shared between the reporting sidebar and editors. */
export const useProjectStore = defineStore('project', {
  state: () => ({
    project: null as Project | null,
    design: null as Design | null,
  }),
  getters: {
    readonly: (s) => s.project?.readonly ?? false,
  },
  actions: {
    async load(id: string, force = false) {
      const mine = ++turn;
      if (!force && this.project?.id === id) return;
      if (this.project?.id !== id) this.project = this.design = null;
      try {
        const project = await api<Project>('GET', `/api/v1/pentestprojects/${id}/`);
        const design = await api<Design>('GET', `/api/v1/projecttypes/${project.project_type}/`);
        if (mine !== turn) return;
        this.project = project;
        this.design = design;
      } catch (e) {
        if (mine === turn) throw e;
      }
    },
    clear() {
      turn++;
      this.project = null;
      this.design = null;
    },
    /** With the id, because the last change is sent when somebody has left the project already. */
    async updateProject(id: string, data: Partial<Project> & Record<string, unknown>) {
      const project = await api<Project>('PATCH', `/api/v1/pentestprojects/${id}/`, data);
      const design = project.project_type === this.design?.id ? this.design : await api<Design>('GET', `/api/v1/projecttypes/${project.project_type}/`);
      if (this.project?.id === id) {
        turn++;
        this.project = project;
        this.design = design;
      }
      return project;
    },
    applyFinding(finding: Finding) {
      if (!this.project) return;
      const i = this.project.findings.findIndex((f) => f.id === finding.id);
      if (i >= 0) this.project.findings[i] = finding;
      else this.project.findings.push(finding);
    },
    removeFinding(id: string) {
      if (this.project) this.project.findings = this.project.findings.filter((f) => f.id !== id);
    },
  },
});
