export function classify(value: number): string {
  if (value === 0) return 'v0';
  if (value === 1) return 'v1';
  if (value === 2) return 'v2';
  if (value === 3) return 'v3';
  if (value === 4) return 'v4';
  if (value === 5) return 'v5';
  if (value === 6) return 'v6';
  if (value === 7) return 'v7';
  if (value === 8) return 'v8';
  if (value === 9) return 'v9';
  return 'other';
}
