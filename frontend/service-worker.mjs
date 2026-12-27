import { createHash } from 'node:crypto';
import { readFile, readdir } from 'node:fs/promises';

const template = new URL('./sw.js', import.meta.url);
const publicDirectory = new URL('./public/', import.meta.url);
// Pages that never open the application, and the Linux desktop app's font.
const excluded =
  /^\/(about\/|splashscreen\.html$|assets\/inter-[^/]*\.(css|woff2)$)|\.map$/;

/** @param {string} source @param {string[]} files @param {string} release */
export function renderServiceWorker(source, files, release) {
  return source
    .replace('__THELXINOE_RELEASE__', release)
    .replace('/* __THELXINOE_FILES__ */ []', JSON.stringify(files));
}

// Writes sw.js with every file of the build, so a release opens without its server.
/** @returns {import('vite').Plugin} */
export function serviceWorker() {
  return {
    name: 'thelxinoe-service-worker',
    configureServer(server) {
      server.middlewares.use('/sw.js', async (_request, response) => {
        response.setHeader('Content-Type', 'text/javascript');
        response.end(
          renderServiceWorker(await readFile(template, 'utf8'), [], 'dev'),
        );
      });
    },
    // After the HTML pages are emitted.
    generateBundle: {
      order: 'post',
      async handler(_options, bundle) {
        const output = Object.values(bundle);
        const published = await readdir(publicDirectory);
        const files = [
          ...output.map((file) => `/${file.fileName}`),
          ...published.map((name) => `/${name}`),
        ]
          .filter((path) => !excluded.test(path))
          .sort();
        const release = createHash('sha256');
        for (const file of output)
          release
            .update(file.fileName)
            .update(file.type === 'asset' ? file.source : file.code);
        for (const name of published)
          release
            .update(name)
            .update(await readFile(new URL(name, publicDirectory)));
        this.emitFile({
          type: 'asset',
          fileName: 'sw.js',
          source: renderServiceWorker(
            await readFile(template, 'utf8'),
            files,
            release.digest('hex').slice(0, 16),
          ),
        });
      },
    },
  };
}
