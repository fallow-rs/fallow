export const isExternal = (id: string): boolean => id.startsWith("node:");
export const shouldBundle = (id: string): boolean => !isExternal(id);
