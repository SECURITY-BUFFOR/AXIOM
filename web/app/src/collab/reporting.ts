// Live session of a project's report: sections, findings and comments.

import type { Comment, ReportingData, TextRange } from '@/api/types';
import { CollabSession, within } from './engine';

export class ReportingSession extends CollabSession<ReportingData> {
  /** Comments on `path` or anything below it, oldest first. */
  commentsFor(path: string): Comment[] {
    const all = Object.values(this.state.data?.comments ?? {}) as Comment[];
    return all.filter((c) => within(c.path, path)).sort((a, b) => a.created.localeCompare(b.created));
  }

  /** New comment on a field (optionally on a text range); resolves with the stored comment. */
  async createComment(path: string, rangeNow: () => TextRange | null, text: string): Promise<Comment> {
    // Ranges refer to the text with our changes: let them arrive first.
    await this.settle().catch(() => undefined);
    const range = rangeNow();
    return (await this.create('comments', { path, text, ...(range ? { text_range: range } : {}) })) as Comment;
  }

  protected onKey(path: string, value: unknown, mine: boolean) {
    const [kind, id, key] = path.split('.');
    const comment = kind === 'comments' && key === 'path' ? this.state.data?.comments[id] : undefined;
    // The list entry with the comment was removed: it is on the whole list now, not on a passage.
    if (comment && comment.path !== value && within(comment.path, String(value))) comment.text_range = null;
    super.onKey(path, value, mine);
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
