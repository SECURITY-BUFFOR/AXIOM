// The full lodash function (callable for chaining, with every method), as templates expect it.
// lodash-es exports it as its default export; its type package does not declare that export.
import * as lodashModule from 'lodash-es';
import type { LoDashStatic } from 'lodash';

const lodash = (lodashModule as unknown as { default: LoDashStatic }).default;

export default lodash;
