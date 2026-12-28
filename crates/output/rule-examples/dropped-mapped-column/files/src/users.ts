type Client = { user: { findMany: () => Promise<{ email: string }[]> } };

export const listUsers = (db: Client) => db.user.findMany();
