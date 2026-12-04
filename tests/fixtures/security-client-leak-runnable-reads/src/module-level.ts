const key = process.env.MODULE_LEVEL_SECRET;

export const label = 'label';
export const keyLength = (): number => key?.length ?? 0;
