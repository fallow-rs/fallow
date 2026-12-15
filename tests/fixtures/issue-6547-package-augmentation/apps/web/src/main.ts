import { getRouter } from '@acme/lib';

declare module '@acme/lib' {
  interface Register {
    router: { navigate: (to: string) => void };
  }

  interface Store {
    name: string;
  }

  namespace Plugins {
    interface Options {
      debug: boolean;
    }
  }
}

getRouter().navigate('/');
