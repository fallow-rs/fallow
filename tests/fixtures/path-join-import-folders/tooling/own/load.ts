import path from 'node:path';

export const loadSibling = (name: string) => import(path.join(__dirname, name));

export const unused = 1;
