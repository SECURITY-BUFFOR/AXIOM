// Live session of a project's report: sections, findings and comments.

import type { Comment, ReportingData, TextRange } from '@/api/types';
import { CollabSession, within } from './engine';

export class ReportingSession extends CollabSession<ReportingData> {
  constructor() {
    super('reporting');
  }

  /** Comments on `path` or anything below it, oldest first. */
  commentsFor(path: string): Comment[] {
    const all = Object.values(this.state.data?.comments ?? {}) as Comment[];
    return all.filter((c) => within(c.path, path)).sort((a, b) => a.created.localeCompare(b.created));
  }

  /** New comment on a field (optionally on a text range); resolves with the stored comment. */
  async createComment(path: string, range: TextRange | null, text: string): Promise<Comment> {
    // Ranges refer to the text with our changes: let them arrive first.
    await this.settle().catch(() => undefined);
    return (await this.create('comments', { path, text, ...(range ? { text_range: range } : {}) })) as Comment;
  }

  protected applyDelete(path: string) {
    super.applyDelete(path);
    // Comments on a deleted finding or section go with it.
    const [kind, id] = path.split('.');
    if ((kind === 'findings' || kind === 'sections') && id && this.state.data) {
      for (const [cid, c] of Object.entries(this.state.data.comments ?? {})) if (within((c as Comment).path, `${kind}.${id}`)) delete this.state.data.comments[cid];
    }
  }
}

/** The report of the project that is open. */
export const reportingCollab = new ReportingSession();
