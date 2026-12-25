import path from 'node:path';
import { fileURLToPath } from 'node:url';
const here = path.dirname(fileURLToPath(import.meta.url));
const HREF = fileURLToPath(new URL('./pages/e.astro', import.meta.url));
const URLP = new URL('./pages/f.astro', import.meta.url);
const STR = './src/integrations/pages/g.astro';
export const VERSION = '1';
export function local() {
  return { name: 'local', hooks: { 'astro:config:setup': ({ injectRoute, addClientDirective, addDevToolbarApp, addRenderer }) => {
    injectRoute({ pattern: 'd', entrypoint: path.join(here, 'pages', 'd.astro') });
    injectRoute({ pattern: 'e', entrypoint: HREF });
    injectRoute({ pattern: 'f', entrypoint: URLP });
    injectRoute({ pattern: 'g', entrypoint: STR });
    injectRoute({ pattern: 'h', entrypoint: new URL('./pages/h.astro', import.meta.url).href });
    addClientDirective({ name: 'x', entrypoint: './src/lib/directive.ts' });
    addRenderer({ name: 'r', clientEntrypoint: './src/lib/client.ts', serverEntrypoint: './src/lib/server.ts' });
    addDevToolbarApp({ id: 't', name: 't', icon: 't', entrypoint: import.meta.resolve('../lib/toolbar.ts') });
  }, 'astro:config:done': ({ setAdapter }) => {
    setAdapter({ name: 'ad', serverEntrypoint: './src/lib/adapter.ts', previewEntrypoint: './src/lib/preview.ts', exports: ['handler'], supportedAstroFeatures: {} });
  } } };
}
