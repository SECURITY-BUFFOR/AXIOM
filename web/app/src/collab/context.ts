// What field components (markdown editors, inputs, lists) need from a live session; provided by
// the pages that edit report content or notes.

import type { InjectionKey } from 'vue';
import type { ChangeSet, EditorSelection } from '@codemirror/state';
import type { Comment, TextRange } from '@/api/types';
import type { CollabSession, RemoteCursor, UpdateKeyOptions } from './engine';
import { reportingCollab } from './reporting';

export type { RemoteCursor } from './engine';

export interface FieldCollab {
  readonly canWrite: boolean;
  /** Whether comments can be made on fields of this session. */
  readonly supportsComments: boolean;
  updateKey(path: string, value: unknown, opts?: UpdateKeyOptions): void;
  /** Replace a text (plain inputs); sent as a minimal change. */
  setText(path: string, text: string): void;
  /** A change made in an editor. False when it is not taken: the editor has to show the stored text again. */
  updateText(path: string, changes: ChangeSet, selection?: EditorSelection | null): boolean;
  setAwareness(path: string | null, selection?: EditorSelection | null): void;
  remoteCursors(path: string): RemoteCursor[];
  comments(path: string): Comment[];
  /** Remote changes of a text field, already rebased over local ones. */
  onRemoteChanges(path: string, cb: (changes: ChangeSet) => void): () => void;
  /** `range` is asked for when the comment is sent: others may type until then. */
  createComment(path: string, range: () => TextRange | null, text: string): Promise<unknown>;
}

export const FIELD_COLLAB: InjectionKey<FieldCollab> = Symbol('field-collab');

/** Field access to any session (notes: no comments). */
export function fieldCollabFor(session: CollabSession<object>): FieldCollab {
  return {
    get canWrite() {
      return session.canWrite;
    },
    supportsComments: false,
    updateKey: (path, value, opts) => session.updateKey(path, value, opts),
    setText: (path, text) => session.setText(path, text),
    updateText: (path, changes, selection) => session.updateText(path, changes, selection),
    setAwareness: (path, selection) => session.setAwareness(path, selection),
    remoteCursors: (path) => session.remoteCursors(path),
    comments: () => [],
    onRemoteChanges: (path, cb) => session.onRemoteChanges(path, cb),
    createComment: () => Promise.reject(new Error('Comments are not available here.')),
  };
}

/** Field access to the report session, with comments. */
export function reportingFieldCollab(): FieldCollab {
  const session = reportingCollab;
  return {
    ...fieldCollabFor(session as unknown as CollabSession<object>),
    get canWrite() {
      return session.canWrite;
    },
    supportsComments: true,
    comments: (path) => session.commentsFor(path).filter((c) => c.path === path),
    createComment: (path, range, text) => session.createComment(path, range, text),
  };
}
