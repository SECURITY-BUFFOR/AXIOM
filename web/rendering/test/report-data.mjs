// Test-only stand-in for the host's data builder (S05): turns raw design preview data or project
// data into the data object the template runtime expects. Good enough for rendering tests; the
// real formatting lives in the render host.
import { assessVector } from '../../app/src/util/cvss.ts';

/** Field definitions as a list of {id, type, …} from either the v1 (object) or v2 (list) format. */
function fieldList(defs) {
  if (Array.isArray(defs)) return defs;
  if (defs && typeof defs === 'object') return Object.entries(defs).map(([id, d]) => ({ id, ...d }));
  return [];
}

function formatValue(def, value) {
  if (!def) return value;
  switch (def.type) {
    case 'cvss': {
      const r = assessVector(typeof value === 'string' ? value : '');
      return { ...r, vector: typeof value === 'string' && value ? value : 'n/a' };
    }
    case 'cwe': {
      if (!value) return null;
      const id = Number(String(value).replace(/^CWE-/i, ''));
      return { value, id, name: null, description: null, parent: null, parents: [] };
    }
    case 'enum': {
      if (value === null || value === undefined) return null;
      const choice = (def.choices ?? []).find((c) => c.value === value);
      return { value, label: choice?.label ?? value };
    }
    case 'user':
      return null;
    case 'list':
      return Array.isArray(value) ? value.map((v) => formatValue(def.items, v)) : [];
    case 'object': {
      const props = fieldList(def.properties);
      const out = { ...(value ?? {}) };
      for (const p of props) out[p.id] = formatValue(p, value?.[p.id] ?? p.default ?? null);
      return out;
    }
    default:
      return value;
  }
}

function formatFields(defs, values) {
  const out = { ...(values ?? {}) };
  for (const def of defs) {
    const raw = values && def.id in values ? values[def.id] : (def.default ?? null);
    out[def.id] = formatValue(def, raw);
  }
  return out;
}

function reportFieldDefs(design) {
  const defs = [];
  if (design.report_fields) defs.push(...fieldList(design.report_fields));
  for (const section of design.report_sections ?? []) {
    for (const f of section.fields ?? []) if (typeof f === 'object') defs.push(f);
  }
  return defs;
}

/**
 * Builds the data object. `source`: `{report, findings, pentesters?}` with raw values
 * (findings as flat field objects, or project findings with `data`).
 */
export function buildReportData(design, source, { id = 'report-id', language } = {}) {
  const report = formatFields(reportFieldDefs(design), source.report ?? {});
  report.id = id;
  report.created = '2025-03-04T10:00:00Z';
  report.language = language ?? design.language ?? 'en';
  report.tags = [];
  const findingDefs = fieldList(design.finding_fields);
  const findings = (source.findings ?? []).map((f, i) => {
    const values = f.data ?? f;
    return {
      ...formatFields(findingDefs, values),
      id: f.id ?? `finding-${i + 1}`,
      created: f.created ?? '2025-03-04T10:00:00Z',
      order: i + 1,
    };
  });
  findings.sort((a, b) => (b.cvss?.score ?? 0) - (a.cvss?.score ?? 0));
  findings.forEach((f, i) => (f.order = i + 1));
  return {
    report,
    finding_groups: [{ label: '', findings }],
    pentesters: (source.pentesters ?? []).map((p) => ({ roles: [], ...p })),
  };
}
