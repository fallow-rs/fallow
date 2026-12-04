'use client';

import { createPublicEnv } from './env';

export const View = () => String(createPublicEnv());
