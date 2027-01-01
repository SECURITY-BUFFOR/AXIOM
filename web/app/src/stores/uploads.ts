// Uploads into the fieldwork of projects. They go on, into the project where they were started,
// while somebody looks at something else.
import { computed, reactive, ref } from 'vue';
import { api, ApiError, apiUpload } from '@/api/client';
import type { FieldworkItem } from '@/api/types';
import { askBeforeClosing } from '@/composables/unsaved';

export type Upload = { key: number; project: string; name: string; progress: number; done: boolean; error: string };
export type Picked = { file: File; dirs: string[] };

const all = ref<Upload[]>([]);
const running = (u: Upload) => !u.done && !u.error;
let next = 0;
askBeforeClosing(() => all.value.some(running));

/** The uploads into one project. */
export function useUploads(project: () => string) {
  const uploads = computed(() => all.value.filter((u) => u.project === project()));
  return {
    uploads,
    uploading: computed(() => uploads.value.some(running)),
    /** Takes finished uploads off the list, with `failed` also those that did not work. */
    clear(failed = false) {
      const old = uploads.value.filter((u) => u.done || (failed && u.error));
      all.value = all.value.filter((u) => !old.includes(u));
    },
  };
}

/** Uploads files below `parent`; `items` are what the project has already. Returns the names of those that failed. */
export async function uploadFiles(project: string, files: Picked[], parent: string | null, items: FieldworkItem[]): Promise<string[]> {
  const base = `/api/v1/pentestprojects/${project}/fieldwork`;
  const folders = items.filter((i) => i.kind === 'folder');
  /** Create (or reuse) the folders of a relative path; returns the last folder's id. */
  async function folderFor(dirs: string[]): Promise<string | null> {
    let cur = parent;
    for (const name of dirs) {
      // Names are unique per folder ignoring case (server rule).
      let folder = folders.find((i) => i.parent === cur && i.name.toLowerCase() === name.toLowerCase());
      if (!folder) {
        folder = await api<FieldworkItem>('POST', `${base}/folders/`, { name, parent: cur });
        folders.push(folder);
      }
      cur = folder.id;
    }
    return cur;
  }

  const entries = files.map(({ file, dirs }) => ({ file, dirs, u: reactive<Upload>({ key: next++, project, name: [...dirs, file.name].join('/'), progress: 0, done: false, error: '' }) }));
  all.value = [...all.value, ...entries.map((e) => e.u)];
  for (const { file, dirs, u } of entries) {
    try {
      const folder = await folderFor(dirs);
      const fd = new FormData();
      if (folder) fd.append('parent', folder);
      fd.append('file', file, file.name);
      await apiUpload(`${base}/upload/`, fd, (p) => (u.progress = p));
      u.done = true;
    } catch (e) {
      u.error = e instanceof ApiError ? e.messages.join(' ') : String(e);
    }
  }
  return entries.filter(({ u }) => u.error).map(({ u }) => u.name);
}
