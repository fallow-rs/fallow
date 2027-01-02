import path from 'node:path';

export const loadOwn = (file: string) => import(path.join(__dirname, '..', file));
