'use client';

import { signingKey } from './env';

export const View = () => String(signingKey());
