export const load = async <T>(id: string): Promise<T> => (await import(id)) as T;
