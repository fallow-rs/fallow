import { load } from '../tooling/join.ts';
import { loadAbsolute } from '../tooling/resolve.ts';
import { loadIndex, loadNested } from '../tooling/nested/parents.ts';
import { loadPackage, loadPlugin } from '../tooling/plugins.ts';
import { loadSibling } from '../tooling/own/load.ts';

await Promise.all([
  load('a'),
  loadAbsolute('b'),
  loadNested('c'),
  loadIndex('d'),
  loadPackage('e'),
  loadPlugin('f'),
  loadSibling('g'),
]);
