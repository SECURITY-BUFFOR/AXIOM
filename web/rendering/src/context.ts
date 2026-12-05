// State of the render job running in this page. A page renders exactly one job, so the state is
// module level; `startJob` creates it.
import { MessageLog } from './messages';

export interface JobState {
  log: MessageLog;
  /** Names visible in template expressions (report, findings, helpers…). */
  scope: Record<string, unknown>;
  /** Report language (BCP 47 tag) used for defaults such as date formatting. */
  language: string;
}

let state: JobState | null = null;

export function startJob(language: string): JobState {
  state = { log: new MessageLog(), scope: {}, language };
  return state;
}

export function job(): JobState {
  if (!state) throw new Error('No render job is running');
  return state;
}
