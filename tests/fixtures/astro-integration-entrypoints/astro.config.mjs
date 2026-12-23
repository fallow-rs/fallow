import './src/lib/log.ts';
import { local } from './src/integrations/local.ts';
export default { integrations: [local(), { name: 'inline', hooks: { 'astro:config:setup': (params) => {
  params.injectRoute({ pattern: 'a', entrypoint: './src/routes/a.astro' });
  params.injectRoute({ pattern: 'b', entrypoint: 'src/routes/b.ts', entryPoint: './src/routes/deprecated.ts' });
  params.injectRoute({ pattern: 'c', entryPoint: './src/routes/c.tsx' });
  params.injectRoute({ pattern: 'gone', entrypoint: './src/routes/gone.astro' });
  params.addMiddleware({ order: 'pre', entrypoint: new URL('./src/routes/mw.ts', import.meta.url) });
} } }] };
