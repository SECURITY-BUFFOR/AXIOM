// CVSS vectors in the browser: version detection, validation, scores and severity levels.
// Same behaviour as the `axiom-cvss` crate (both are checked against
// crates/axiom-cvss/tests/vectors.json). Implemented from FIRST's specifications: CVSS v2.0
// guide, CVSS v3.0 / v3.1 specification documents, CVSS v4.0 specification and its MacroVector
// lookup table.

export type Level = 'critical' | 'high' | 'medium' | 'low' | 'info';
export type CvssVersion = 'CVSS:2.0' | 'CVSS:3.0' | 'CVSS:3.1' | 'CVSS:4.0';

/** Levels, most severe first. */
export const LEVELS: readonly Level[] = ['critical', 'high', 'medium', 'low', 'info'];

export const LEVEL_LABELS: Record<Level, string> = {
  critical: 'Critical',
  high: 'High',
  medium: 'Medium',
  low: 'Low',
  info: 'Info',
};

/** 5 for critical down to 1 for info. */
export const LEVEL_NUMBERS: Record<Level, number> = { critical: 5, high: 4, medium: 3, low: 2, info: 1 };

/** Level of a score: 9.0–10.0 critical, 7.0–8.9 high, 4.0–6.9 medium, 0.1–3.9 low, 0 or none info. */
export function ratingForScore(score: number | null | undefined): Level {
  if (score == null || Number.isNaN(score)) return 'info';
  if (score >= 9) return 'critical';
  if (score >= 7) return 'high';
  if (score >= 4) return 'medium';
  if (score > 0) return 'low';
  return 'info';
}

export interface CvssResult {
  /** The input, trimmed. */
  vector: string;
  /** null when there is no valid vector. */
  version: CvssVersion | null;
  /** Same as `final`. */
  score: number | null;
  level: Level;
  level_number: number;
  base: number | null;
  /** v2/v3.x only, when the vector defines a temporal metric. */
  temporal: number | null;
  /** v2/v3.x only, when the vector defines an environmental metric. */
  environmental: number | null;
  /** Most specific score: environmental, else temporal, else base; v4.0: the single score. */
  final: number | null;
}

// ---------------------------------------------------------------------------------------------
// Parsing and validation

type MetricTable = Record<string, { values: readonly string[]; required: boolean }>;

function table(required: Record<string, string[]>, optional: Record<string, string[]>): MetricTable {
  const t: MetricTable = {};
  for (const [k, values] of Object.entries(required)) t[k] = { values, required: true };
  for (const [k, values] of Object.entries(optional)) t[k] = { values, required: false };
  return t;
}

const CIA3 = ['H', 'L', 'N'];
const REQ = ['X', 'H', 'M', 'L'];

/** CVSS v2.0 guide, table 13. */
const V2_METRICS = table(
  { AV: ['L', 'A', 'N'], AC: ['H', 'M', 'L'], Au: ['M', 'S', 'N'], C: ['N', 'P', 'C'], I: ['N', 'P', 'C'], A: ['N', 'P', 'C'] },
  {
    E: ['U', 'POC', 'F', 'H', 'ND'],
    RL: ['OF', 'TF', 'W', 'U', 'ND'],
    RC: ['UC', 'UR', 'C', 'ND'],
    CDP: ['N', 'L', 'LM', 'MH', 'H', 'ND'],
    TD: ['N', 'L', 'M', 'H', 'ND'],
    CR: ['L', 'M', 'H', 'ND'],
    IR: ['L', 'M', 'H', 'ND'],
    AR: ['L', 'M', 'H', 'ND'],
  },
);

/** CVSS v3.0 / v3.1 specification, section 6. */
const V3_METRICS = table(
  { AV: ['N', 'A', 'L', 'P'], AC: ['L', 'H'], PR: ['N', 'L', 'H'], UI: ['N', 'R'], S: ['U', 'C'], C: CIA3, I: CIA3, A: CIA3 },
  {
    E: ['X', 'H', 'F', 'P', 'U'],
    RL: ['X', 'U', 'W', 'T', 'O'],
    RC: ['X', 'C', 'R', 'U'],
    CR: REQ,
    IR: REQ,
    AR: REQ,
    MAV: ['X', 'N', 'A', 'L', 'P'],
    MAC: ['X', 'L', 'H'],
    MPR: ['X', 'N', 'L', 'H'],
    MUI: ['X', 'N', 'R'],
    MS: ['X', 'U', 'C'],
    MC: ['X', ...CIA3],
    MI: ['X', ...CIA3],
    MA: ['X', ...CIA3],
  },
);

/** CVSS v4.0 specification, section 7. */
const V4_METRICS = table(
  {
    AV: ['N', 'A', 'L', 'P'],
    AC: ['L', 'H'],
    AT: ['N', 'P'],
    PR: ['N', 'L', 'H'],
    UI: ['N', 'P', 'A'],
    VC: CIA3,
    VI: CIA3,
    VA: CIA3,
    SC: CIA3,
    SI: CIA3,
    SA: CIA3,
  },
  {
    E: ['X', 'A', 'P', 'U'],
    CR: REQ,
    IR: REQ,
    AR: REQ,
    MAV: ['X', 'N', 'A', 'L', 'P'],
    MAC: ['X', 'L', 'H'],
    MAT: ['X', 'N', 'P'],
    MPR: ['X', 'N', 'L', 'H'],
    MUI: ['X', 'N', 'P', 'A'],
    MVC: ['X', ...CIA3],
    MVI: ['X', ...CIA3],
    MVA: ['X', ...CIA3],
    MSC: ['X', ...CIA3],
    MSI: ['X', 'S', ...CIA3],
    MSA: ['X', 'S', ...CIA3],
    S: ['X', 'N', 'P'],
    AU: ['X', 'N', 'Y'],
    R: ['X', 'A', 'U', 'I'],
    V: ['X', 'D', 'C'],
    RE: ['X', 'L', 'M', 'H'],
    U: ['X', 'Clear', 'Green', 'Amber', 'Red'],
  },
);

type Metrics = Map<string, string>;

interface Parsed {
  version: CvssVersion;
  metrics: Metrics;
}

function isNoVector(s: string): boolean {
  return s === '' || s.toLowerCase() === 'n/a';
}

/** Version and metric part; v2 vectors may come wrapped in parentheses or with a `CVSS2#` prefix. */
function splitVersion(s: string): [CvssVersion, string] | null {
  for (const v of ['CVSS:4.0', 'CVSS:3.1', 'CVSS:3.0'] as const) {
    if (s.startsWith(`${v}/`)) return [v, s.slice(v.length + 1)];
  }
  if (s.startsWith('CVSS:')) return null;
  let body = s;
  if (body.startsWith('(') && body.endsWith(')')) body = body.slice(1, -1);
  if (body.startsWith('CVSS2#')) body = body.slice('CVSS2#'.length);
  return ['CVSS:2.0', body];
}

function parse(input: string): Parsed | null {
  const s = input.trim();
  if (isNoVector(s)) return null;
  const split = splitVersion(s);
  if (!split) return null;
  const [version, body] = split;
  const defs = version === 'CVSS:4.0' ? V4_METRICS : version === 'CVSS:2.0' ? V2_METRICS : V3_METRICS;
  const metrics: Metrics = new Map();
  for (const part of body.split('/')) {
    const colon = part.indexOf(':');
    if (colon < 0) return null;
    const key = part.slice(0, colon);
    const value = part.slice(colon + 1);
    if (!Object.hasOwn(defs, key) || !defs[key].values.includes(value) || metrics.has(key)) return null;
    metrics.set(key, value);
  }
  for (const [key, def] of Object.entries(defs)) {
    if (def.required && !metrics.has(key)) return null;
  }
  return { version, metrics };
}

/** Version of a valid vector, else null. */
export function vectorVersion(vector: string | null | undefined): CvssVersion | null {
  return parse(vector ?? '')?.version ?? null;
}

/** True for a valid vector of any supported version. */
export function vectorIsValid(vector: string | null | undefined): boolean {
  return parse(vector ?? '') !== null;
}

/** Field validation: `n/a`/empty always passes; otherwise a valid vector, of `version` when given. */
export function vectorFitsField(vector: string | null | undefined, version: string | null | undefined): boolean {
  const s = (vector ?? '').trim();
  if (isNoVector(s)) return true;
  const v = vectorVersion(s);
  return v !== null && (!version || v === version);
}

// ---------------------------------------------------------------------------------------------
// Shared helpers

const get = (m: Metrics, key: string, fallback: string): string => m.get(key) ?? fallback;

const anyDefined = (m: Metrics, keys: string[], notDefined: string): boolean =>
  keys.some((k) => m.has(k) && m.get(k) !== notDefined);

/** `x` to the power `n` by repeated multiplication (bit-identical to the Rust implementation). */
function powN(x: number, n: number): number {
  let r = 1;
  for (let i = 0; i < n; i++) r *= x;
  return r;
}

interface Scores {
  base: number;
  temporal: number | null;
  environmental: number | null;
}

// ---------------------------------------------------------------------------------------------
// CVSS v2.0 (guide section 3.2)

/** round_to_1_decimal, half up, after fixing the input to five decimals. */
function round1(x: number): number {
  const scaled = Math.round(x * 100000);
  return Math.floor((scaled + 5000) / 10000) / 10;
}

const V2_AV: Record<string, number> = { L: 0.395, A: 0.646, N: 1 };
const V2_AC: Record<string, number> = { H: 0.35, M: 0.61, L: 0.71 };
const V2_AU: Record<string, number> = { M: 0.45, S: 0.56, N: 0.704 };
const V2_CIA: Record<string, number> = { N: 0, P: 0.275, C: 0.66 };
const V2_E: Record<string, number> = { U: 0.85, POC: 0.9, F: 0.95, H: 1, ND: 1 };
const V2_RL: Record<string, number> = { OF: 0.87, TF: 0.9, W: 0.95, U: 1, ND: 1 };
const V2_RC: Record<string, number> = { UC: 0.9, UR: 0.95, C: 1, ND: 1 };
const V2_CDP: Record<string, number> = { N: 0, L: 0.1, LM: 0.3, MH: 0.4, H: 0.5, ND: 0 };
const V2_TD: Record<string, number> = { N: 0, L: 0.25, M: 0.75, H: 1, ND: 1 };
const V2_REQ: Record<string, number> = { L: 0.5, M: 1, H: 1.51, ND: 1 };

function v2BaseEquation(impact: number, exploitability: number): number {
  const f = impact === 0 ? 0 : 1.176;
  return round1((0.6 * impact + 0.4 * exploitability - 1.5) * f);
}

function scoreV2(m: Metrics): Scores {
  const c = V2_CIA[get(m, 'C', 'N')];
  const i = V2_CIA[get(m, 'I', 'N')];
  const a = V2_CIA[get(m, 'A', 'N')];
  const exploitability = 20 * V2_AV[get(m, 'AV', 'N')] * V2_AC[get(m, 'AC', 'L')] * V2_AU[get(m, 'Au', 'N')];
  const impact = 10.41 * (1 - (1 - c) * (1 - i) * (1 - a));
  const base = v2BaseEquation(impact, exploitability);
  const temporalFactor = V2_E[get(m, 'E', 'ND')] * V2_RL[get(m, 'RL', 'ND')] * V2_RC[get(m, 'RC', 'ND')];
  const temporal = round1(base * temporalFactor);
  const adjustedImpact = Math.min(
    10.41 *
      (1 -
        (1 - c * V2_REQ[get(m, 'CR', 'ND')]) * (1 - i * V2_REQ[get(m, 'IR', 'ND')]) * (1 - a * V2_REQ[get(m, 'AR', 'ND')])),
    10,
  );
  const adjustedTemporal = round1(v2BaseEquation(adjustedImpact, exploitability) * temporalFactor);
  const environmental = round1(
    (adjustedTemporal + (10 - adjustedTemporal) * V2_CDP[get(m, 'CDP', 'ND')]) * V2_TD[get(m, 'TD', 'ND')],
  );
  return {
    base,
    temporal: anyDefined(m, ['E', 'RL', 'RC'], 'ND') ? temporal : null,
    environmental: anyDefined(m, ['CDP', 'TD', 'CR', 'IR', 'AR'], 'ND') ? environmental : null,
  };
}

// ---------------------------------------------------------------------------------------------
// CVSS v3.0 / v3.1 (specification section 7)

/** "Round up" to one decimal with the integer technique of the v3.1 specification, appendix A. */
function roundUp(x: number): number {
  const scaled = Math.round(x * 100000);
  if (scaled % 10000 === 0) return scaled / 100000;
  return (Math.floor(scaled / 10000) + 1) / 10;
}

const V3_AV: Record<string, number> = { N: 0.85, A: 0.62, L: 0.55, P: 0.2 };
const V3_AC: Record<string, number> = { L: 0.77, H: 0.44 };
const V3_UI: Record<string, number> = { N: 0.85, R: 0.62 };
const V3_CIA: Record<string, number> = { H: 0.56, L: 0.22, N: 0 };
const V3_E: Record<string, number> = { X: 1, H: 1, F: 0.97, P: 0.94, U: 0.91 };
const V3_RL: Record<string, number> = { X: 1, U: 1, W: 0.97, T: 0.96, O: 0.95 };
const V3_RC: Record<string, number> = { X: 1, C: 1, R: 0.96, U: 0.92 };
const V3_REQ: Record<string, number> = { X: 1, H: 1.5, M: 1, L: 0.5 };

function v3Privileges(v: string, scopeChanged: boolean): number {
  if (v === 'N') return 0.85;
  if (v === 'L') return scopeChanged ? 0.68 : 0.62;
  return scopeChanged ? 0.5 : 0.27;
}

/** Modified metric, falling back to the base metric when absent or X. */
function modified(m: Metrics, baseKey: string, modifiedKey: string): string {
  const v = m.get(modifiedKey);
  return v !== undefined && v !== 'X' ? v : get(m, baseKey, 'X');
}

function scoreV3(version: CvssVersion, m: Metrics): Scores {
  const scopeChanged = get(m, 'S', 'U') === 'C';
  const iss = 1 - (1 - V3_CIA[get(m, 'C', 'N')]) * (1 - V3_CIA[get(m, 'I', 'N')]) * (1 - V3_CIA[get(m, 'A', 'N')]);
  const impact = scopeChanged ? 7.52 * (iss - 0.029) - 3.25 * powN(iss - 0.02, 15) : 6.42 * iss;
  const exploitability =
    8.22 * V3_AV[get(m, 'AV', 'N')] * V3_AC[get(m, 'AC', 'L')] * v3Privileges(get(m, 'PR', 'N'), scopeChanged) * V3_UI[get(m, 'UI', 'N')];
  let base: number;
  if (impact <= 0) base = 0;
  else if (scopeChanged) base = roundUp(Math.min(1.08 * (impact + exploitability), 10));
  else base = roundUp(Math.min(impact + exploitability, 10));

  const threat = V3_E[get(m, 'E', 'X')] * V3_RL[get(m, 'RL', 'X')] * V3_RC[get(m, 'RC', 'X')];
  const temporal = roundUp(base * threat);

  const mScopeChanged = modified(m, 'S', 'MS') === 'C';
  const miss = Math.min(
    1 -
      (1 - V3_REQ[get(m, 'CR', 'X')] * V3_CIA[modified(m, 'C', 'MC')]) *
        (1 - V3_REQ[get(m, 'IR', 'X')] * V3_CIA[modified(m, 'I', 'MI')]) *
        (1 - V3_REQ[get(m, 'AR', 'X')] * V3_CIA[modified(m, 'A', 'MA')]),
    0.915,
  );
  let mImpact: number;
  if (!mScopeChanged) mImpact = 6.42 * miss;
  else if (version === 'CVSS:3.0') mImpact = 7.52 * (miss - 0.029) - 3.25 * powN(miss - 0.02, 15);
  else mImpact = 7.52 * (miss - 0.029) - 3.25 * powN(miss * 0.9731 - 0.02, 13);
  const mExploitability =
    8.22 *
    V3_AV[modified(m, 'AV', 'MAV')] *
    V3_AC[modified(m, 'AC', 'MAC')] *
    v3Privileges(modified(m, 'PR', 'MPR'), mScopeChanged) *
    V3_UI[modified(m, 'UI', 'MUI')];
  let environmental: number;
  if (mImpact <= 0) environmental = 0;
  else if (mScopeChanged) environmental = roundUp(roundUp(Math.min(1.08 * (mImpact + mExploitability), 10)) * threat);
  else environmental = roundUp(roundUp(Math.min(mImpact + mExploitability, 10)) * threat);

  return {
    base,
    temporal: anyDefined(m, ['E', 'RL', 'RC'], 'X') ? temporal : null,
    environmental: anyDefined(m, ['CR', 'IR', 'AR', 'MAV', 'MAC', 'MPR', 'MUI', 'MS', 'MC', 'MI', 'MA'], 'X')
      ? environmental
      : null,
  };
}

// ---------------------------------------------------------------------------------------------
// CVSS v4.0 (specification section 8: MacroVectors and interpolation)

// MacroVector scores: the lookup table published by FIRST with the CVSS v4.0 specification
// (section 8.3; `cvss_lookup.js` of the FIRST CVSS v4.0 calculator, Copyright FIRST, Red Hat,
// and contributors, BSD-2-Clause). Keys are the levels of EQ1…EQ6.
// prettier-ignore
const MACRO_SCORES: Record<string, number> = {
  '000000': 10, '000001': 9.9, '000010': 9.8, '000011': 9.5, '000020': 9.5, '000021': 9.2, '000100': 10, '000101': 9.6, '000110': 9.3,
  '000111': 8.7, '000120': 9.1, '000121': 8.1, '000200': 9.3, '000201': 9, '000210': 8.9, '000211': 8, '000220': 8.1, '000221': 6.8,
  '001000': 9.8, '001001': 9.5, '001010': 9.5, '001011': 9.2, '001020': 9, '001021': 8.4, '001100': 9.3, '001101': 9.2, '001110': 8.9,
  '001111': 8.1, '001120': 8.1, '001121': 6.5, '001200': 8.8, '001201': 8, '001210': 7.8, '001211': 7, '001220': 6.9, '001221': 4.8,
  '002001': 9.2, '002011': 8.2, '002021': 7.2, '002101': 7.9, '002111': 6.9, '002121': 5, '002201': 6.9, '002211': 5.5, '002221': 2.7,
  '010000': 9.9, '010001': 9.7, '010010': 9.5, '010011': 9.2, '010020': 9.2, '010021': 8.5, '010100': 9.5, '010101': 9.1, '010110': 9,
  '010111': 8.3, '010120': 8.4, '010121': 7.1, '010200': 9.2, '010201': 8.1, '010210': 8.2, '010211': 7.1, '010220': 7.2, '010221': 5.3,
  '011000': 9.5, '011001': 9.3, '011010': 9.2, '011011': 8.5, '011020': 8.5, '011021': 7.3, '011100': 9.2, '011101': 8.2, '011110': 8,
  '011111': 7.2, '011120': 7, '011121': 5.9, '011200': 8.4, '011201': 7, '011210': 7.1, '011211': 5.2, '011220': 5, '011221': 3,
  '012001': 8.6, '012011': 7.5, '012021': 5.2, '012101': 7.1, '012111': 5.2, '012121': 2.9, '012201': 6.3, '012211': 2.9, '012221': 1.7,
  '100000': 9.8, '100001': 9.5, '100010': 9.4, '100011': 8.7, '100020': 9.1, '100021': 8.1, '100100': 9.4, '100101': 8.9, '100110': 8.6,
  '100111': 7.4, '100120': 7.7, '100121': 6.4, '100200': 8.7, '100201': 7.5, '100210': 7.4, '100211': 6.3, '100220': 6.3, '100221': 4.9,
  '101000': 9.4, '101001': 8.9, '101010': 8.8, '101011': 7.7, '101020': 7.6, '101021': 6.7, '101100': 8.6, '101101': 7.6, '101110': 7.4,
  '101111': 5.8, '101120': 5.9, '101121': 5, '101200': 7.2, '101201': 5.7, '101210': 5.7, '101211': 5.2, '101220': 5.2, '101221': 2.5,
  '102001': 8.3, '102011': 7, '102021': 5.4, '102101': 6.5, '102111': 5.8, '102121': 2.6, '102201': 5.3, '102211': 2.1, '102221': 1.3,
  '110000': 9.5, '110001': 9, '110010': 8.8, '110011': 7.6, '110020': 7.6, '110021': 7, '110100': 9, '110101': 7.7, '110110': 7.5,
  '110111': 6.2, '110120': 6.1, '110121': 5.3, '110200': 7.7, '110201': 6.6, '110210': 6.8, '110211': 5.9, '110220': 5.2, '110221': 3,
  '111000': 8.9, '111001': 7.8, '111010': 7.6, '111011': 6.7, '111020': 6.2, '111021': 5.8, '111100': 7.4, '111101': 5.9, '111110': 5.7,
  '111111': 5.7, '111120': 4.7, '111121': 2.3, '111200': 6.1, '111201': 5.2, '111210': 5.7, '111211': 2.9, '111220': 2.4, '111221': 1.6,
  '112001': 7.1, '112011': 5.9, '112021': 3, '112101': 5.8, '112111': 2.6, '112121': 1.5, '112201': 2.3, '112211': 1.3, '112221': 0.6,
  '200000': 9.3, '200001': 8.7, '200010': 8.6, '200011': 7.2, '200020': 7.5, '200021': 5.8, '200100': 8.6, '200101': 7.4, '200110': 7.4,
  '200111': 6.1, '200120': 5.6, '200121': 3.4, '200200': 7, '200201': 5.4, '200210': 5.2, '200211': 4, '200220': 4, '200221': 2.2,
  '201000': 8.5, '201001': 7.5, '201010': 7.4, '201011': 5.5, '201020': 6.2, '201021': 5.1, '201100': 7.2, '201101': 5.7, '201110': 5.5,
  '201111': 4.1, '201120': 4.6, '201121': 1.9, '201200': 5.3, '201201': 3.6, '201210': 3.4, '201211': 1.9, '201220': 1.9, '201221': 0.8,
  '202001': 6.4, '202011': 5.1, '202021': 2, '202101': 4.7, '202111': 2.1, '202121': 1.1, '202201': 2.4, '202211': 0.9, '202221': 0.4,
  '210000': 8.8, '210001': 7.5, '210010': 7.3, '210011': 5.3, '210020': 6, '210021': 5, '210100': 7.3, '210101': 5.5, '210110': 5.9,
  '210111': 4, '210120': 4.1, '210121': 2, '210200': 5.4, '210201': 4.3, '210210': 4.5, '210211': 2.2, '210220': 2, '210221': 1.1,
  '211000': 7.5, '211001': 5.5, '211010': 5.8, '211011': 4.5, '211020': 4, '211021': 2.1, '211100': 6.1, '211101': 5.1, '211110': 4.8,
  '211111': 1.8, '211120': 2, '211121': 0.9, '211200': 4.6, '211201': 1.8, '211210': 1.7, '211211': 0.7, '211220': 0.8, '211221': 0.2,
  '212001': 5.3, '212011': 2.4, '212021': 1.4, '212101': 2.4, '212111': 1.2, '212121': 0.5, '212201': 1, '212211': 0.3, '212221': 0.1,
};

// Severity distances are measured in steps of 0.1 and depths are scaled the same way, as in FIRST's
// reference calculator, so results agree with it to the last bit (vectors that land exactly on a
// rounding boundary would otherwise round differently).

/** Values of each metric from most to least severe; SC/SI/SA share a scale on which only SI/SA reach S. */
const V4_ORDER: Record<string, readonly string[]> = {
  AV: ['N', 'A', 'L', 'P'],
  PR: ['N', 'L', 'H'],
  UI: ['N', 'P', 'A'],
  AC: ['L', 'H'],
  AT: ['N', 'P'],
  VC: ['H', 'L', 'N'],
  VI: ['H', 'L', 'N'],
  VA: ['H', 'L', 'N'],
  SC: ['S', 'H', 'L', 'N'],
  SI: ['S', 'H', 'L', 'N'],
  SA: ['S', 'H', 'L', 'N'],
  CR: ['H', 'M', 'L'],
  IR: ['H', 'M', 'L'],
  AR: ['H', 'M', 'L'],
};
const STEPS = [0, 0.1, 0.2, 0.3];

/** Distance of a value from the most severe value of its metric, in steps of 0.1. */
const severityLevel = (metric: string, value: string): number => STEPS[Math.max(0, V4_ORDER[metric].indexOf(value))];

/** Metric values after the environmental rules: modified metrics override, E:X = A, CR/IR/AR:X = H. */
function v4Effective(m: Metrics): (metric: string) => string {
  return (metric) => {
    if (metric === 'E') {
      const v = get(m, 'E', 'X');
      return v === 'X' ? 'A' : v;
    }
    if (metric === 'CR' || metric === 'IR' || metric === 'AR') {
      const v = get(m, metric, 'X');
      return v === 'X' ? 'H' : v;
    }
    const mod = m.get(`M${metric}`);
    return mod !== undefined && mod !== 'X' ? mod : get(m, metric, 'N');
  };
}

// Highest severity vectors of each MacroVector level (specification tables 24–30, in the order of
// FIRST's reference data), restricted to the metrics of the equivalence set.
const EQ1_HIGHEST = [['AV:N/PR:N/UI:N'], ['AV:A/PR:N/UI:N', 'AV:N/PR:L/UI:N', 'AV:N/PR:N/UI:P'], ['AV:P/PR:N/UI:N', 'AV:A/PR:L/UI:P']];
const EQ2_HIGHEST = [['AC:L/AT:N'], ['AC:H/AT:N', 'AC:L/AT:P']];
const EQ36_HIGHEST: Record<string, string[]> = {
  '00': ['VC:H/VI:H/VA:H/CR:H/IR:H/AR:H'],
  '01': ['VC:H/VI:H/VA:L/CR:M/IR:M/AR:H', 'VC:H/VI:H/VA:H/CR:M/IR:M/AR:M'],
  '10': ['VC:L/VI:H/VA:H/CR:H/IR:H/AR:H', 'VC:H/VI:L/VA:H/CR:H/IR:H/AR:H'],
  '11': [
    'VC:L/VI:H/VA:L/CR:H/IR:M/AR:H',
    'VC:L/VI:H/VA:H/CR:H/IR:M/AR:M',
    'VC:H/VI:L/VA:H/CR:M/IR:H/AR:M',
    'VC:H/VI:L/VA:L/CR:M/IR:H/AR:H',
    'VC:L/VI:L/VA:H/CR:H/IR:H/AR:M',
  ],
  '21': ['VC:L/VI:L/VA:L/CR:H/IR:H/AR:H'],
};
const EQ4_HIGHEST = [['SC:H/SI:S/SA:S'], ['SC:H/SI:H/SA:H'], ['SC:L/SI:L/SA:L']];

// Depth of each level as published with FIRST's reference data (maximal severity distance + 1), in steps.
const EQ1_DEPTH = [1, 4, 5];
const EQ2_DEPTH = [1, 2];
const EQ36_DEPTH: Record<string, number> = { '00': 7, '01': 6, '10': 8, '11': 8, '21': 10 };
const EQ4_DEPTH = [6, 5, 4];

/** Per-metric distances of the vector from a highest severity vector. */
function distances(e: (metric: string) => string, highest: string): number[] {
  return highest.split('/').map((part) => {
    const [k, v] = part.split(':');
    return severityLevel(k, e(k)) - severityLevel(k, v);
  });
}

const sum = (xs: number[]) => xs.reduce((a, x) => a + x, 0);

/**
 * Severity distance inside the MacroVector for one equivalence set, from the first highest vector
 * the vector is reachable from; null when there is none (the caller then measures every set from
 * its last highest vector).
 */
function setDistance(e: (metric: string) => string, highest: string[], useLast: boolean): number | null {
  if (useLast) return sum(distances(e, highest[highest.length - 1]));
  for (const h of highest) {
    const d = distances(e, h);
    if (d.every((x) => x >= 0)) return sum(d);
  }
  return null;
}

function scoreV4(m: Metrics): number {
  const e = v4Effective(m);
  const is = (k: string, v: string) => e(k) === v;
  if (['VC', 'VI', 'VA', 'SC', 'SI', 'SA'].every((k) => is(k, 'N'))) return 0;

  let eq1: number;
  if (is('AV', 'N') && is('PR', 'N') && is('UI', 'N')) eq1 = 0;
  else if ((is('AV', 'N') || is('PR', 'N') || is('UI', 'N')) && !is('AV', 'P')) eq1 = 1;
  else eq1 = 2;
  const eq2 = is('AC', 'L') && is('AT', 'N') ? 0 : 1;
  let eq3: number;
  if (is('VC', 'H') && is('VI', 'H')) eq3 = 0;
  else if (is('VC', 'H') || is('VI', 'H') || is('VA', 'H')) eq3 = 1;
  else eq3 = 2;
  let eq4: number;
  if (is('SI', 'S') || is('SA', 'S')) eq4 = 0;
  else if (is('SC', 'H') || is('SI', 'H') || is('SA', 'H')) eq4 = 1;
  else eq4 = 2;
  const eq5 = e('E') === 'A' ? 0 : e('E') === 'P' ? 1 : 2;
  const eq6 = (is('CR', 'H') && is('VC', 'H')) || (is('IR', 'H') && is('VI', 'H')) || (is('AR', 'H') && is('VA', 'H')) ? 0 : 1;

  const mv = [eq1, eq2, eq3, eq4, eq5, eq6];
  const lookup = (levels: number[]): number | null => MACRO_SCORES[levels.join('')] ?? null;
  const withLevel = (i: number, level: number) => mv.map((l, j) => (j === i ? level : l));
  const score = lookup(mv);
  if (score === null) return 0;

  // Next lower MacroVector of EQ3+EQ6 (table 30): 00 → higher of 01 and 10, 01/10 → 11, 11 → 21.
  let lower36: number | null = null;
  if (eq3 === 0 && eq6 === 0) {
    const a = lookup(withLevel(5, 1));
    const b = lookup(withLevel(2, 1));
    lower36 = a !== null && b !== null ? Math.max(a, b) : (a ?? b);
  } else if (eq6 === 1 && eq3 < 2) lower36 = lookup(withLevel(2, eq3 + 1));
  else if (eq3 === 1 && eq6 === 0) lower36 = lookup(withLevel(5, 1));

  const key36 = `${eq3}${eq6}`;
  const sets = [EQ1_HIGHEST[eq1], EQ2_HIGHEST[eq2], EQ36_HIGHEST[key36], EQ4_HIGHEST[eq4]];
  let dist = sets.map((h) => setDistance(e, h, false));
  if (dist.some((d) => d === null)) dist = sets.map((h) => setDistance(e, h, true));
  const parts: [number | null, number, number][] = [
    [lookup(withLevel(0, eq1 + 1)), dist[0] ?? 0, EQ1_DEPTH[eq1]],
    [lookup(withLevel(1, eq2 + 1)), dist[1] ?? 0, EQ2_DEPTH[eq2]],
    [lower36, dist[2] ?? 0, EQ36_DEPTH[key36]],
    [lookup(withLevel(3, eq4 + 1)), dist[3] ?? 0, EQ4_DEPTH[eq4]],
    [lookup(withLevel(4, eq5 + 1)), 0, 1],
  ];
  let total = 0;
  let count = 0;
  for (const [lower, d, depth] of parts) {
    if (lower === null) continue;
    total += (score - lower) * (d / (depth * 0.1));
    count += 1;
  }
  const mean = count === 0 ? 0 : total / count;
  const v = Math.min(Math.max(score - mean, 0), 10);
  return Math.round(v * 10) / 10;
}

// ---------------------------------------------------------------------------------------------
// Public API

/** Evaluate a vector. Empty, `n/a` and invalid vectors give no score and level info. */
export function assessVector(vector: string | null | undefined): CvssResult {
  const text = (vector ?? '').trim();
  const parsed = parse(text);
  if (!parsed) {
    return { vector: text, version: null, score: null, level: 'info', level_number: 1, base: null, temporal: null, environmental: null, final: null };
  }
  const { version, metrics } = parsed;
  const s: Scores =
    version === 'CVSS:4.0'
      ? { base: scoreV4(metrics), temporal: null, environmental: null }
      : version === 'CVSS:2.0'
        ? scoreV2(metrics)
        : scoreV3(version, metrics);
  const final = s.environmental ?? s.temporal ?? s.base;
  const level = ratingForScore(final);
  return { vector: text, version, score: final, level, level_number: LEVEL_NUMBERS[level], ...s, final };
}

/** Final score of a vector, or null (empty, `n/a`, invalid). */
export function finalScoreOf(vector: string | null | undefined): number | null {
  return assessVector(vector).final;
}

/** Level of a vector (info when there is no score). */
export function vectorRating(vector: string | null | undefined): Level {
  return assessVector(vector).level;
}

/**
 * A finding's risk from its data: the score of its `cvss` field, and as level the finding's
 * `severity` value when it holds a level name, otherwise the level of the score.
 */
export function findingRisk(data: Record<string, unknown> | null | undefined): { score: number | null; level: Level } {
  const cvss = data?.cvss;
  const score = typeof cvss === 'string' ? finalScoreOf(cvss) : null;
  const severity = data?.severity;
  const level = typeof severity === 'string' && (LEVELS as readonly string[]).includes(severity) ? (severity as Level) : ratingForScore(score);
  return { score, level };
}
