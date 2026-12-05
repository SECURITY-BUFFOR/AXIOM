import { defineStore } from 'pinia';
import { api } from '@/api/client';
import type { Design, Finding, Project, Section } from '@/api/types';

/** Current project with its design; shared between the reporting sidebar and editors. */
export const useProjectStore = defineStore('project', {
  state: () => ({
    project: null as Project | null,
    design: null as Design | null,
    loading: false,
  }),
  getters: {
    sortedFindings(s): Finding[] {
      const f = s.project?.findings ?? [];
      return [...f].sort((a, b) => a.order - b.order);
    },
    readonly: (s) => s.project?.readonly ?? false,
  },
  actions: {
    async load(id: string, force = false) {
      if (!force && this.project?.id === id) return;
      this.loading = true;
      try {
        const project = await api<Project>('GET', `/api/v1/pentestprojects/${id}/`);
        const design = await api<Design>('GET', `/api/v1/projecttypes/${project.project_type}/`);
        this.project = project;
        this.design = design;
      } finally {
        this.loading = false;
      }
    },
    clear() {
      this.project = null;
      this.design = null;
    },
    async updateProject(data: Partial<Project> & Record<string, unknown>) {
      const res = await api<Project>('PATCH', `/api/v1/pentestprojects/${this.project!.id}/`, data);
      this.project = res;
      if (res.project_type !== this.design?.id) this.design = await api<Design>('GET', `/api/v1/projecttypes/${res.project_type}/`);
      return res;
    },
    applySection(section: Section) {
      if (!this.project) return;
      const i = this.project.sections.findIndex((s) => s.id === section.id);
      if (i >= 0) this.project.sections[i] = section;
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
