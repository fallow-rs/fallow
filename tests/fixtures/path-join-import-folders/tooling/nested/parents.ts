import path from 'node:path';

export const loadNested = (name: string) => import(path.join(__dirname, '../..', `${name}.ts`));

export const loadIndex = (name: string) => import(path.join(__dirname, '../..', `${name}/index.ts`));
