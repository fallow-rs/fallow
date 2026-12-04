import { loadShared } from './shared-helper';

export const proxy = (url: string): Promise<Response> => fetch(url);

export const loadBoth = (url: string): Promise<Response> => loadShared(url);
