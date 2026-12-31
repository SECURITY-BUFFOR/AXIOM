// Thin fetch wrapper for the AXIOM API: same-origin cookies, JSON bodies, API-style errors.

export class ApiError extends Error {
  status: number;
  data: unknown;
  constructor(status: number, data: unknown, message?: string) {
    super(message || `HTTP ${status}`);
    this.status = status;
    this.data = data;
  }
  /** `code` from `{detail, code}` bodies. */
  get code(): string | undefined {
    const d = this.data as { code?: unknown } | null;
    // A field named `code` (for example an MFA code) arrives as a list of messages, not an error code.
    return typeof d?.code === 'string' ? d.code : undefined;
  }
  /** Flatten DRF-style errors into readable lines. */
  get messages(): string[] {
    const d = this.data;
    if (!d) return [this.message];
    if (typeof d === 'string') return [d];
    if (Array.isArray(d)) return d.map(String);
    const out: string[] = [];
    for (const [k, v] of Object.entries(d as Record<string, unknown>)) {
      if (k === 'code' && typeof v === 'string') continue;
      if (Array.isArray(v)) out.push(...v.map((x) => (k === 'detail' || k === 'non_field_errors' || k === 'code' ? String(x) : `${k}: ${x}`)));
      else if (typeof v === 'string') out.push(k === 'detail' ? v : `${k}: ${v}`);
      else if (v && typeof v === 'object') out.push(`${k}: ${JSON.stringify(v)}`);
    }
    return out.length ? out : [this.message];
  }
}

function cookie(name: string): string | undefined {
  return document.cookie
    .split(';')
    .map((c) => c.trim())
    .find((c) => c.startsWith(name + '='))
    ?.slice(name.length + 1);
}

let signedOut = () => {};
/** `then` is called when the server no longer knows who is there. */
export const whenSignedOut = (then: () => void) => (signedOut = then);
/** The error for an answer that is one. */
export function refused(status: number, data: unknown): ApiError {
  const error = new ApiError(status, data);
  if (error.code === 'not_authenticated') signedOut();
  return error;
}

export type Method = 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE';

async function parse(res: Response): Promise<unknown> {
  if (res.status === 204) return null;
  const ct = res.headers.get('content-type') || '';
  if (ct.includes('application/json')) return res.json();
  return res.text();
}

export async function api<T = unknown>(method: Method, path: string, body?: unknown, init: RequestInit = {}): Promise<T> {
  const headers: Record<string, string> = { Accept: 'application/json', ...((init.headers as Record<string, string>) || {}) };
  let payload: BodyInit | undefined;
  if (body instanceof FormData) {
    payload = body;
    const token = cookie('csrftoken');
    if (token) headers['X-CSRFToken'] = token;
  } else if (body !== undefined) {
    headers['Content-Type'] = 'application/json';
    payload = JSON.stringify(body);
  }
  const res = await fetch(path, { ...init, method, headers, body: payload, credentials: 'same-origin' });
  const data = await parse(res);
  if (!res.ok) throw refused(res.status, data);
  return data as T;
}

export async function apiBlob(method: Method, path: string, body?: unknown): Promise<{ blob: Blob; filename: string | null }> {
  const headers: Record<string, string> = {};
  let payload: BodyInit | undefined;
  if (body !== undefined) {
    headers['Content-Type'] = 'application/json';
    payload = JSON.stringify(body);
  }
  const res = await fetch(path, { method, headers, body: payload, credentials: 'same-origin' });
  if (!res.ok) throw refused(res.status, await parse(res));
  return { blob: await res.blob(), filename: filenameIn(res.headers.get('content-disposition') || '') };
}
/** The server sends the name twice: with `_` for everything that is not plain, and encoded. */
function filenameIn(disposition: string): string | null {
  const encoded = /filename\*=UTF-8''([^;]+)/i.exec(disposition);
  if (encoded) return decodeURIComponent(encoded[1]);
  return /filename="?([^";]+)/i.exec(disposition)?.[1] ?? null;
}

export function download(blob: Blob, filename: string) {
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

export type Page<T> = { next: string | null; previous: string | null; results: T[] };

/** Fetch every page of a cursor-paginated list. */
export async function apiAll<T>(path: string): Promise<T[]> {
  const out: T[] = [];
  let url: string | null = path;
  while (url) {
    const page: Page<T> | T[] = await api<Page<T> | T[]>('GET', url.replace(/^https?:\/\/[^/]+/, ''));
    // Some endpoints return a plain list instead of pages.
    if (Array.isArray(page)) return [...out, ...page];
    out.push(...page.results);
    url = page.next;
  }
  return out;
}

export function qs(params: Record<string, string | number | boolean | string[] | undefined | null>): string {
  const sp = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) {
    if (v === undefined || v === null || v === '') continue;
    if (Array.isArray(v)) v.forEach((x) => sp.append(k, x));
    else sp.set(k, String(v));
  }
  const s = sp.toString();
  return s ? `?${s}` : '';
}

/** Multipart POST with upload progress (0..1); same CSRF handling as `api`. */
export function apiUpload<T = unknown>(path: string, form: FormData, onProgress?: (fraction: number) => void, signal?: AbortSignal): Promise<T> {
  return new Promise((resolve, reject) => {
    const xhr = new XMLHttpRequest();
    xhr.open('POST', path);
    xhr.withCredentials = true;
    xhr.setRequestHeader('Accept', 'application/json');
    const token = cookie('csrftoken');
    if (token) xhr.setRequestHeader('X-CSRFToken', token);
    xhr.upload.onprogress = (e) => {
      if (e.lengthComputable) onProgress?.(e.loaded / e.total);
    };
    xhr.onload = () => {
      let data: unknown = xhr.responseText;
      try {
        data = xhr.responseText ? JSON.parse(xhr.responseText) : null;
      } catch {
        /* not JSON */
      }
      if (xhr.status >= 200 && xhr.status < 300) resolve(data as T);
      else reject(refused(xhr.status, data));
    };
    xhr.onerror = () => reject(new ApiError(0, null, 'Network error'));
    xhr.onabort = () => reject(new ApiError(0, null, 'Upload cancelled'));
    signal?.addEventListener('abort', () => xhr.abort());
    xhr.send(form);
  });
}
