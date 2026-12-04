import { classify } from './classify';
import { scaleA } from './scale-a';
import { usedValue } from '@lib/values';

export const run = (value: number): string => classify(scaleA(value) + usedValue);
