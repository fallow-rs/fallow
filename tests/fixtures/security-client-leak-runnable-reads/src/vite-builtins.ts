export const buildInfo = {
  dev: import.meta.env.DEV,
  prod: import.meta.env.PROD,
  ssr: import.meta.env.SSR,
  base: import.meta.env.BASE_URL,
  mode: import.meta.env.MODE,
};
