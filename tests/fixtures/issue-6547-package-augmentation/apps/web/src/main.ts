import { getRouter } from '@acme/lib';

declare module '@acme/lib' {
  interface Register {
    router: { navigate: (to: string) => void };
  }
}

getRouter().navigate('/');
