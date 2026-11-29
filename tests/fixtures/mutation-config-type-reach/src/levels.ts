export type Level = 0 | 1;

export const isRetry = (level: Level): boolean => level > 0;
