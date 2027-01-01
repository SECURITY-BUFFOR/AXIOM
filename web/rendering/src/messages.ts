// Messages collected while rendering. The host passes them on unchanged (S01 message format).

export type MessageLevel = 'error' | 'warning' | 'info' | 'debug';

export interface MessageLocation {
  /** `design` for the report template; the host may fill in `id` and `name`. */
  type?: string;
  id?: string | null;
  name?: string | null;
  /** `report_template` for the template itself, `markdown` for compiled markdown text. */
  path?: string | null;
  /** 1-based line and column inside the compiled source. */
  line?: number;
  column?: number;
}

export interface RenderMessage {
  level: MessageLevel;
  message: string;
  details: string | null;
  location: MessageLocation | null;
}

/** This many errors and as many other messages are kept; a script in a text can make any number. */
const MAX_MESSAGES = 500;
const MAX_DETAILS = 10_000;

export class MessageLog {
  readonly list: RenderMessage[] = [];
  private readonly seen = new Set<string>();
  private errors = 0;
  private dropped = 0;

  add(level: MessageLevel, message: string, details?: string | null, location?: MessageLocation | null): void {
    const kept = level === 'error' ? this.errors : this.list.length - this.errors;
    if (kept >= MAX_MESSAGES) {
      this.dropped++;
      return;
    }
    const text = details && details.length > MAX_DETAILS ? `${details.slice(0, MAX_DETAILS)}…` : details;
    const entry: RenderMessage = { level, message, details: text ?? null, location: location ?? null };
    const key = JSON.stringify([level, message, entry.details, entry.location]);
    if (this.seen.has(key)) return;
    this.seen.add(key);
    if (level === 'error') this.errors++;
    this.list.push(entry);
  }

  error(message: string, details?: string | null, location?: MessageLocation | null): void {
    this.add('error', message, details, location);
  }

  warning(message: string, details?: string | null, location?: MessageLocation | null): void {
    this.add('warning', message, details, location);
  }

  /** Messages in the order they were added, plus a note when the list was cut. */
  result(): RenderMessage[] {
    if (!this.dropped) return [...this.list];
    return [
      ...this.list,
      { level: 'info', message: 'Further messages were omitted', details: `${this.dropped} more`, location: null },
    ];
  }
}

export function errorText(err: unknown): string {
  if (err instanceof Error) return err.message || err.name;
  if (typeof err === 'string') return err;
  try {
    return JSON.stringify(err);
  } catch {
    return String(err);
  }
}
