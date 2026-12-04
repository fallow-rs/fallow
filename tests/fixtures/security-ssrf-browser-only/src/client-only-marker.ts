import 'client-only';

export const loadMarked = (url: string): Promise<Response> => fetch(url);
