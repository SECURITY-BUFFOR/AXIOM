// Order and grouping of findings in the editor (spec S07). Same rules as the Rust module
// `axiom_fields::finding_order`; both run crates/axiom-fields/tests/finding_order_cases.json
// (see findingOrder.check.mjs).
//
// Findings are the API objects (`{id, created, order, data}`); `order` is the stored manual
// position. The returned groups hold the same objects (they are not copied or changed).

import { LEVEL_LABELS, LEVEL_NUMBERS, LEVELS, finalScoreOf, ratingForScore } from './cvss.ts';
import type { Level } from './cvss.ts';

type FieldLike = { id: string; type: string; choices?: { value: string; label?: string | null }[] };
type SortSpec = { field: string; order?: string };
type DesignLike = {
  finding_fields: FieldLike[];
  finding_ordering: SortSpec[];
  finding_grouping: SortSpec[] | null;
};
type FindingLike = { id: string; created?: string; order?: number | null; data: Record<string, unknown> };

export type FindingGroup<T> = { label: string; findings: T[] };
/** Display name of a user id. */
export type UserName = (id: string) => string | null | undefined;

const SEVERITY = 'severity';

/** True when the stored order decides: manual order is on, or the design defines no ordering. */
export function isManualOrder(design: DesignLike | null | undefined, overrideOrder: boolean): boolean {
  return overrideOrder || !design?.finding_ordering?.length;
}

type Key = { kind: 'num'; v: number } | { kind: 'bool'; v: boolean } | { kind: 'text'; v: string } | { kind: 'missing' };
const MISSING: Key = { kind: 'missing' };
const RANK = { num: 0, bool: 1, text: 2, missing: 3 } as const;

function cmpAsc(a: Key, b: Key): number {
  if (a.kind !== b.kind) return RANK[a.kind] - RANK[b.kind];
  if (a.kind === 'missing') return 0;
  if (a.kind === 'num') return a.v === (b as typeof a).v ? 0 : a.v < (b as typeof a).v ? -1 : 1;
  if (a.kind === 'bool') return a.v === (b as typeof a).v ? 0 : a.v ? 1 : -1;
  const bv = (b as typeof a).v;
  return a.v === bv ? 0 : a.v < bv ? -1 : 1;
}
const cmpDir = (a: Key, b: Key, order?: string) => (order === 'desc' ? -cmpAsc(a, b) : cmpAsc(a, b));

const textKey = (s: string): Key => (s === '' ? MISSING : { kind: 'text', v: s.toLowerCase() });
const fieldOf = (design: DesignLike, id: string) => design.finding_fields?.find((f) => f.id === id);
const scoreOf = (v: unknown): number | null => (typeof v === 'string' ? finalScoreOf(v) : null);
const userOf = (v: unknown, userName?: UserName): string | null =>
  typeof v === 'string' && v ? (userName?.(v) ?? v) : null;

/** The finding's level: its `severity` enum value when the design has one, else the CVSS level. */
export function findingLevel(design: DesignLike, f: FindingLike): Level {
  const sev = f.data?.[SEVERITY];
  if (fieldOf(design, SEVERITY)?.type === 'enum' && typeof sev === 'string' && (LEVELS as readonly string[]).includes(sev)) return sev as Level;
  return ratingForScore(scoreOf(f.data?.cvss));
}

function keyOf(design: DesignLike, id: string, f: FindingLike, userName?: UserName): Key {
  const field = fieldOf(design, id);
  if (!field) return id === SEVERITY ? { kind: 'num', v: LEVEL_NUMBERS[findingLevel(design, f)] } : MISSING;
  const v = f.data?.[id];
  switch (field.type) {
    case 'cvss':
      return { kind: 'num', v: scoreOf(v) ?? -1 };
    case 'number':
      return typeof v === 'number' ? { kind: 'num', v } : MISSING;
    case 'boolean':
      return typeof v === 'boolean' ? { kind: 'bool', v } : MISSING;
    case 'date':
      return typeof v === 'string' && v ? { kind: 'text', v } : MISSING;
    case 'enum': {
      if (typeof v !== 'string' || !v) return MISSING;
      const values = (field.choices ?? []).map((c) => c.value);
      const pos = values.indexOf(v);
      return { kind: 'num', v: pos < 0 ? values.length : pos };
    }
    case 'user': {
      const name = userOf(v, userName);
      return name == null ? MISSING : textKey(name);
    }
    case 'object':
    case 'list':
      return MISSING;
    default:
      if (v == null) return MISSING;
      return textKey(typeof v === 'string' ? v : JSON.stringify(v));
  }
}

function groupLabel(design: DesignLike, id: string, f: FindingLike, userName?: UserName): string {
  const field = fieldOf(design, id);
  if (!field) return id === SEVERITY ? LEVEL_LABELS[findingLevel(design, f)] : '';
  const v = f.data?.[id];
  switch (field.type) {
    case 'enum':
      if (typeof v !== 'string' || !v) return '';
      return field.choices?.find((c) => c.value === v)?.label || v;
    case 'cvss':
      return LEVEL_LABELS[ratingForScore(scoreOf(v))];
    case 'user':
      return userOf(v, userName) ?? '';
    default:
      if (v == null) return '';
      return typeof v === 'string' ? v : JSON.stringify(v);
  }
}

function groupKey(design: DesignLike, id: string, f: FindingLike, userName?: UserName): Key {
  if (fieldOf(design, id)?.type === 'cvss') return { kind: 'num', v: LEVEL_NUMBERS[ratingForScore(scoreOf(f.data?.[id]))] };
  return keyOf(design, id, f, userName);
}

/** Findings grouped (one group with label "" without grouping) and ordered by the design's rules. */
export function groupFindings<T extends FindingLike>(
  findings: T[],
  design: DesignLike | null | undefined,
  overrideOrder: boolean,
  userName?: UserName,
): FindingGroup<T>[] {
  const d: DesignLike = design ?? { finding_fields: [], finding_ordering: [], finding_grouping: null };
  const manual = isManualOrder(d, overrideOrder);
  const specs = d.finding_ordering ?? [];
  const stored = (f: T): Key => (typeof f.order === 'number' ? { kind: 'num', v: f.order } : MISSING);
  const created = (f: T): Key => (f.created ? { kind: 'text', v: f.created } : MISSING);
  // Array.prototype.sort is stable: equal findings keep their input order.
  const sorted = [...findings].sort((a, b) => {
    if (manual) {
      const o = cmpAsc(stored(a), stored(b));
      if (o) return o;
    }
    for (const s of specs) {
      const o = cmpDir(keyOf(d, s.field, a, userName), keyOf(d, s.field, b, userName), s.order);
      if (o) return o;
    }
    return cmpAsc(created(a), created(b));
  });
  const g = d.finding_grouping?.[0];
  if (!g) return [{ label: '', findings: sorted }];
  const groups: { key: Key; group: FindingGroup<T> }[] = [];
  for (const f of sorted) {
    const label = groupLabel(d, g.field, f, userName);
    const existing = groups.find((x) => x.group.label === label);
    if (existing) existing.group.findings.push(f);
    else groups.push({ key: groupKey(d, g.field, f, userName), group: { label, findings: [f] } });
  }
  return groups.sort((a, b) => cmpDir(a.key, b.key, g.order)).map((x) => x.group);
}

/** Findings in display order (groups flattened). */
export function sortFindings<T extends FindingLike>(findings: T[], design: DesignLike | null | undefined, overrideOrder: boolean, userName?: UserName): T[] {
  return groupFindings(findings, design, overrideOrder, userName).flatMap((g) => g.findings);
}
