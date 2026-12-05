// Live collaboration sessions of the web app (spec S11). The engine is in `./engine`; the
// report session in `./reporting`.

import type { Note } from '@/api/types';
import { CollabSession } from './engine';

export { CollabSession, diffText, applyText } from './engine';
export type { CollabState, ConnectionState, ConnectOptions, ReloadReason, RemoteCursor, UpdateKeyOptions } from './engine';
export { reportingCollab, ReportingSession } from './reporting';

/** Data of a notes channel: every note by id (tree via `parent` and `order`). */
export type NotesData = { notes: Record<string, Note> };

/** Notes of the open project. */
export const projectNotesCollab = new CollabSession<NotesData>('project-notes');
/** Personal notes of the signed-in user. */
export const userNotesCollab = new CollabSession<NotesData>('user-notes');
/** Notes behind a public share link. */
export const sharedNotesCollab = new CollabSession<NotesData>('shared-notes');
