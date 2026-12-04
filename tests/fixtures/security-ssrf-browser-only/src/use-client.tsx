'use client';

import { loadInBrowser } from './browser-helper';
import { loadShared } from './shared-helper';

export const load = (url: string): Promise<Response> => fetch(url);

export const loadViaHelpers = (url: string): Promise<Response[]> =>
  Promise.all([loadInBrowser(url), loadShared(url)]);
