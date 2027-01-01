import { formatDistanceToNow, format } from 'date-fns';

export function relative(iso: string | null | undefined): string {
  if (!iso) return '';
  return formatDistanceToNow(new Date(iso), { addSuffix: true });
}

export function dateTime(iso: string | null | undefined): string {
  if (!iso) return '';
  return format(new Date(iso), 'yyyy-MM-dd HH:mm');
}

export function exportFilename(prefix: string, name: string, suffix = '.tar.gz'): string {
  const safe = name.replace(/[^A-Za-z0-9_-]+/g, '_').replace(/^_+|_+$/g, '') || 'export';
  return `${prefix}-${safe}${suffix}`;
}

/** "1.4 MB" style sizes (base 1024). */
export function bytes(n: number): string {
  if (n < 1024) return `${n} B`;
  const units = ['KB', 'MB', 'GB', 'TB'];
  let v = n / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v < 10 ? v.toFixed(1) : Math.round(v)} ${units[i]}`;
}

/** A file name from an address; a `%` that is not part of an escape belongs to the name. */
export function decoded(name: string): string {
  try {
    return decodeURIComponent(name);
  } catch {
    return name;
  }
}
