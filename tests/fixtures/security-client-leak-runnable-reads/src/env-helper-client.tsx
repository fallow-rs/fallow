'use client';

import { env } from './env';

export const View = () => String(env('X'));
