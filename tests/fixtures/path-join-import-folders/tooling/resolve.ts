import path from 'node:path';

export const loadAbsolute = (file: string) => import(path.resolve(__dirname, '..', file));
