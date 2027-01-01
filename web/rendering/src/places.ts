// Where a markdown text comes from, so that a message about it names the finding, the report
// field or the note instead of the design.
import { job } from './context';
import type { MessageLocation } from './messages';

type Dict = Record<string, unknown>;
type Matches = (value: string) => boolean;

const TEMPLATE: MessageLocation = { type: 'design', path: 'report_template' };

function isDict(value: unknown): value is Dict {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function list(value: unknown): Dict[] {
  return Array.isArray(value) ? value.filter(isDict) : [];
}

/** Path of the first string in `value` that matches, written like `steps[1].text`, or null. */
function pathOf(value: unknown, matches: Matches, path = ''): string | null {
  if (typeof value === 'string') return matches(value) ? path : null;
  const entries = Array.isArray(value)
    ? value.map((item, i): [string, unknown] => [`${path}[${i}]`, item])
    : isDict(value)
      ? Object.entries(value).map(([key, item]): [string, unknown] => [path ? `${path}.${key}` : key, item])
      : [];
  for (const [where, item] of entries) {
    const found = pathOf(item, matches, where);
    if (found !== null) return found;
  }
  return null;
}

function findIn(data: Dict, matches: Matches): MessageLocation | null {
  const groups = list(data.finding_groups);
  for (const finding of [...groups.flatMap((g) => list(g.findings)), ...list(data.findings)]) {
    const path = pathOf(finding, matches);
    if (path !== null) return { type: 'finding', id: String(finding.id ?? ''), name: String(finding.title ?? ''), path };
  }
  for (const part of list(isDict(data.document) ? data.document.parts : null)) {
    const path = pathOf(part, matches);
    if (path !== null) return { type: 'note', name: String(part.title ?? ''), path };
  }
  const path = pathOf(data.report, matches);
  return path === null ? null : { type: 'report', path };
}

const known = new Map<string, MessageLocation>();

/** Where `text` is in the data of the report. The design, when its template wrote the text. */
export function placeOf(text: string): MessageLocation {
  let place = known.get(text);
  if (!place) {
    const data = job().scope.data as Dict;
    // The template can also have put the text together from several fields.
    const isPart: Matches = (value) => /\{\{|</.test(value) && text.includes(value);
    place = findIn(data, (value) => value === text) ?? findIn(data, isPart) ?? TEMPLATE;
    known.set(text, place);
  }
  return place;
}

export { TEMPLATE as TEMPLATE_PLACE };
