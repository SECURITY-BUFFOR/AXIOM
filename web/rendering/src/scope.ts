// The names available in template expressions (S01 "Names available in template expressions")
// and the `_ctx` object compiled render functions run against.
import lodash from './lodash';
import { computed, getCurrentInstance, warn } from 'vue';
import { job } from './context';

export const LEVELS = ['critical', 'high', 'medium', 'low', 'info'] as const;
export type Level = (typeof LEVELS)[number];

type Dict = Record<string, unknown>;

function isDict(value: unknown): value is Dict {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

/**
 * Risk level of a finding: a `severity` field holding a level (enum `{value}` or plain string)
 * wins, otherwise the level of the `cvss` field, otherwise `info`.
 */
export function findingLevel(finding: unknown): Level {
  if (!isDict(finding)) return 'info';
  const severity = finding.severity;
  const severityValue = isDict(severity) ? severity.value : severity;
  if (typeof severityValue === 'string') {
    const level = severityValue.trim().toLowerCase();
    if ((LEVELS as readonly string[]).includes(level)) return level as Level;
  }
  const cvss = finding.cvss;
  const cvssLevel = isDict(cvss) ? cvss.level : null;
  if (typeof cvssLevel === 'string' && (LEVELS as readonly string[]).includes(cvssLevel)) return cvssLevel as Level;
  return 'info';
}

function orderOf(finding: unknown): number {
  const order = isDict(finding) ? finding.order : undefined;
  return typeof order === 'number' && Number.isFinite(order) ? order : Number.POSITIVE_INFINITY;
}

function byOrder(a: unknown, b: unknown): number {
  const x = orderOf(a);
  const y = orderOf(b);
  if (x === y) return 0;
  return x < y ? -1 : 1;
}

export function capitalize(value: unknown): string {
  if (value === null || value === undefined) return '';
  const text = String(value);
  return text.charAt(0).toUpperCase() + text.slice(1);
}

const DATE_ONLY = /^(\d{4})-(\d{2})-(\d{2})$/;
const DATE_STYLES = new Set(['full', 'long', 'medium', 'short']);

function parseDate(value: string): Date | null {
  const m = DATE_ONLY.exec(value.trim());
  if (m) {
    const date = new Date(Date.UTC(Number(m[1]), Number(m[2]) - 1, Number(m[3])));
    // Reject overflowing values such as 2024-02-31.
    if (date.getUTCMonth() !== Number(m[2]) - 1 || date.getUTCDate() !== Number(m[3])) return null;
    return date;
  }
  if (!/^\d{4}-\d{2}-\d{2}T/.test(value.trim())) return null;
  const date = new Date(value.trim());
  return Number.isNaN(date.getTime()) ? null : date;
}

/**
 * Formats `YYYY-MM-DD` or an ISO date-time. `style`: a dateStyle keyword, an
 * `Intl.DateTimeFormat` options object, or `"iso"`. Dates are shown in UTC unless the options
 * name a time zone. Invalid input is returned unchanged.
 */
export function formatDate(value: unknown, style: unknown = 'long', locale?: string): unknown {
  if (value instanceof Date) value = value.toISOString();
  if (typeof value !== 'string') return value;
  const date = parseDate(value);
  if (!date) return value;
  if (style === 'iso') return date.toISOString().slice(0, 10);
  let options: Intl.DateTimeFormatOptions;
  if (isDict(style)) options = { timeZone: 'UTC', ...(style as Intl.DateTimeFormatOptions) };
  else if (typeof style === 'string' && DATE_STYLES.has(style)) {
    options = { dateStyle: style as Intl.DateTimeFormatOptions['dateStyle'], timeZone: 'UTC' };
  } else return value;
  const locales = [locale, job().language, 'en'].filter((l): l is string => typeof l === 'string' && !!l);
  for (const candidate of locales) {
    try {
      return new Intl.DateTimeFormat(candidate, options).format(date);
    } catch {
      // Invalid locale or options: try the next locale.
    }
  }
  return value;
}

const reportedCssVars = new Set<string>();

/** Value of a CSS custom property on the document root; warning when it is not defined. */
export function cssvar(name: unknown): string {
  const raw = String(name ?? '').trim();
  const property = raw.startsWith('--') ? raw : `--${raw}`;
  const value = getComputedStyle(document.documentElement).getPropertyValue(property).trim();
  if (!value && !reportedCssVars.has(property)) {
    reportedCssVars.add(property);
    job().log.warning(
      'Undefined CSS variable',
      `cssvar("${raw}"): the custom property ${property} is not defined on the document root (:root).`,
    );
  }
  return value;
}

/** Builds the template scope from the S05 data object. */
export function buildScope(data: unknown): Dict {
  const input: Dict = isDict(data) ? data : {};
  const groupsIn = Array.isArray(input.finding_groups) ? input.finding_groups : null;
  let findings: unknown[];
  if (groupsIn) {
    findings = groupsIn.flatMap((g) => (isDict(g) && Array.isArray(g.findings) ? g.findings : []));
  } else {
    findings = Array.isArray(input.findings) ? [...input.findings] : [];
  }
  findings = [...findings].sort(byOrder);
  const finding_groups = groupsIn ?? [{ label: '', findings }];

  const perLevel: Record<Level, unknown[]> = { critical: [], high: [], medium: [], low: [], info: [] };
  for (const f of findings) perLevel[findingLevel(f)].push(f);

  const report: Dict = { ...(isDict(input.report) ? input.report : {}), findings };
  return {
    report,
    findings,
    finding_groups,
    findings_critical: perLevel.critical,
    findings_high: perLevel.high,
    findings_medium: perLevel.medium,
    findings_low: perLevel.low,
    findings_info: perLevel.info,
    finding_stats: {
      count_total: findings.length,
      count_critical: perLevel.critical.length,
      count_high: perLevel.high.length,
      count_medium: perLevel.medium.length,
      count_low: perLevel.low.length,
      count_info: perLevel.info.length,
    },
    pentesters: Array.isArray(input.pentesters) ? input.pentesters : [],
    data: input,
    lodash,
    computed,
    capitalize,
    formatDate,
    cssvar,
  };
}

// Globals that template expressions may use directly (everything else resolves in the scope).
const GLOBALS = new Set(
  (
    'Infinity,undefined,NaN,isFinite,isNaN,parseFloat,parseInt,decodeURI,decodeURIComponent,encodeURI,' +
    'encodeURIComponent,Math,Number,Date,Array,Object,Boolean,String,RegExp,Map,Set,JSON,Intl,BigInt,' +
    'console,Error,Symbol'
  ).split(','),
);

/**
 * The `_ctx` object of a compiled render function: local names (v-for/v-slot variables handed to
 * `<markdown>`) first, then the template scope. Unknown names give a Vue warning (with component
 * trace) and evaluate to `undefined`; `$`-names resolve on the rendering component.
 */
export function scopeContext(local?: Dict | null): object {
  const own: Dict = Object.create(null);
  const lookup = (key: string): { found: boolean; value?: unknown } => {
    if (key in own) return { found: true, value: own[key] };
    if (local && Object.prototype.hasOwnProperty.call(local, key)) return { found: true, value: local[key] };
    const scope = job().scope;
    if (Object.prototype.hasOwnProperty.call(scope, key)) return { found: true, value: scope[key] };
    return { found: false };
  };
  return new Proxy(own, {
    has(_target, key) {
      if (typeof key !== 'string') return false;
      return key[0] !== '_' && !GLOBALS.has(key);
    },
    get(_target, key) {
      if (typeof key !== 'string') return undefined;
      const hit = lookup(key);
      if (hit.found) return hit.value;
      if (key[0] === '$') {
        const proxy = getCurrentInstance()?.proxy as Dict | undefined;
        return proxy ? proxy[key] : undefined;
      }
      warn(`Property "${key}" was accessed during render but is not defined.`);
      return undefined;
    },
    set(target, key, value) {
      (target as Record<string | symbol, unknown>)[key] = value;
      return true;
    },
  });
}
