import { join } from 'node:path';

const root = join(import.meta.dirname, '..');

export const load = (file: string) => import(join(root, file));
