export const env = (name: string): string | undefined => {
  if (typeof window !== 'undefined') {
    return (window as { __ENV__?: Record<string, string> }).__ENV__?.[name];
  }
  return undefined;
};

export const createPublicEnv = () => ({
  SSO_ENABLED: process.env.SSO_CLIENT_SECRET ? 'true' : 'false',
});

function readToken(): string | undefined {
  return process.env.API_TOKEN;
}

export const token = (): string | undefined => readToken();

function readSigningKey(): string | undefined {
  return process.env.SIGNING_KEY;
}

export { readSigningKey as signingKey };
