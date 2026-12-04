'use client';

import * as envModule from './env';

export const View = () => String(envModule.env('X'));
