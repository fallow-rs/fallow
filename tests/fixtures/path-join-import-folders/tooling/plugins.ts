import path from 'node:path';

export const loadPlugin = (name: string) => import(path.join(__dirname, 'plugins', name));

export const loadPackage = (file: string) => import(path.join(__dirname, '../packages', file));
