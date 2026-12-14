import { expect, test } from 'vitest';
import { usedHereAndInTests, usedOnlyInTests } from './utils';

test('helpers', () => {
  expect(usedHereAndInTests()).toBe(1);
  expect(usedOnlyInTests()).toBe(2);
});
