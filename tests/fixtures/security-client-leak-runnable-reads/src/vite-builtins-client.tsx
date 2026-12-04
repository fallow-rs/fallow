'use client';

import { buildInfo } from './vite-builtins';

export const View = () => String(buildInfo);
