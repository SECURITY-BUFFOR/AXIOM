// AI agent chat: thread API and the server-sent event stream of a run.

import { api, ApiError, qs } from '@/api/client';

export type ToolCall = {
  id: string;
  name: string;
  args: Record<string, any>;
  status: 'pending' | 'success' | 'error';
  timestamp?: string;
  output?: any;
};

type ChatEntry = {
  id: string;
  role: 'user' | 'assistant' | 'tool';
  timestamp?: string;
  text?: string;
  reasoning?: string;
  tool_call?: ToolCall;
};

/** The assistant tool that asks the user a question (shown as a question, not as a tool call). */
export const QUESTION_TOOL = 'ask_question';

/** An open question; `interrupt_type` is the API's name for questions. */
type Interrupt = { id: string; value: { interrupt_type: 'question'; question: string; options: string[] } };

export type ThreadSummary = { id: string; project: string | null; title: string; agent: string | null; model: string | null; run_status: string | null; created: string; updated: string };

export type ChatState = {
  threadId: string | null;
  messages: ChatEntry[];
  interrupts: Interrupt[];
  status: string | null;
  error: string | null;
};

export function emptyState(): ChatState {
  return { threadId: null, messages: [], interrupts: [], status: null, error: null };
}

export const listThreads = (project: string) => api<ThreadSummary[]>('GET', `/api/v1/utils/chat/${qs({ project })}`);
export const deleteThread = (id: string) => api('DELETE', `/api/v1/utils/chat/${id}/`);
export const cancelRun = (id: string) => api('POST', `/api/v1/utils/chat/${id}/cancel/`, {});

type StartBody = {
  id?: string | null;
  agent?: string;
  model?: string | null;
  project: string;
  messages?: string[];
  resume?: Record<string, string>;
  context?: Record<string, string | null | undefined>;
};
export const startRun = (body: StartBody) => api<{ thread_id: string; run_id: string }>('POST', '/api/v1/utils/chat/', body);

/** Apply one stream event to the chat state. */
function applyEvent(s: ChatState, ev: any) {
  const c = ev.content;
  switch (ev.type) {
    case 'snapshot':
      s.threadId = c.thread_id;
      s.messages = c.messages || [];
      s.interrupts = c.interrupts || [];
      s.status = c.run_status;
      s.error = c.run_error;
      break;
    case 'text': {
      const m = s.messages.find((x) => x.id === c.id && x.role !== 'tool');
      if (!m) {
        const { replace: _r, ...entry } = c;
        s.messages.push(entry);
      } else if (c.replace) {
        m.text = c.text;
        m.reasoning = c.reasoning;
      } else {
        if (c.text) m.text = (m.text || '') + c.text;
        if (c.reasoning) m.reasoning = (m.reasoning || '') + c.reasoning;
      }
      break;
    }
    case 'tool_call':
      // Some model servers count from zero again in every answer: the time belongs to the id.
      if (!s.messages.some((x) => x.role === 'tool' && x.id === c.id && x.timestamp === c.timestamp)) s.messages.push({ id: c.id, role: 'tool', timestamp: c.timestamp, tool_call: c });
      break;
    case 'tool_call_status': {
      const m = s.messages.filter((x) => x.role === 'tool' && x.id === c.id).pop();
      if (m?.tool_call) Object.assign(m.tool_call, c);
      break;
    }
    case 'interrupt':
      s.interrupts = c || [];
      break;
    case 'error':
      s.error = c;
      break;
    case 'run_status':
      s.status = c.status;
      s.error = c.error ?? s.error;
      s.interrupts = c.interrupts || [];
      break;
  }
}

/** Follow a thread's event stream until the run ends or `signal` aborts. */
export async function followThread(id: string, state: ChatState, signal: AbortSignal) {
  const res = await fetch(`/api/v1/utils/chat/${id}/stream/`, { credentials: 'same-origin', headers: { Accept: 'text/event-stream' }, signal });
  if (!res.ok || !res.body) throw new ApiError(res.status, null, `The chat could not be read (HTTP ${res.status}).`);
  const reader = res.body.pipeThrough(new TextDecoderStream()).getReader();
  let buf = '';
  for (;;) {
    const { value, done } = await reader.read();
    if (done) return;
    buf += value.replace(/\r/g, '');
    let i: number;
    while ((i = buf.indexOf('\n\n')) >= 0) {
      const frame = buf.slice(0, i);
      buf = buf.slice(i + 2);
      const data = frame
        .split('\n')
        .filter((l) => l.startsWith('data:'))
        .map((l) => l.slice(5).trimStart())
        .join('\n');
      if (!data) continue;
      try {
        applyEvent(state, JSON.parse(data));
      } catch {
        /* ignore malformed frames */
      }
    }
  }
}
