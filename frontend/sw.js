// The build fills in its release and files. The page is read from the network
// first, so an online release never serves stale code; offline, this release's
// copy opens and plays device copies. API requests and media are never cached.
const release = '__THELXINOE_RELEASE__';
const files = /* __THELXINOE_FILES__ */ [];
const CACHE = `thelxinoe-app-${release}`;
const precached = new Set(files);
self.addEventListener('install', (event) => {
  event.waitUntil(caches.open(CACHE).then((cache) => cache.addAll(files)));
  self.skipWaiting();
});
self.addEventListener('activate', (event) => {
  event.waitUntil(
    (async () => {
      for (const key of await caches.keys()) {
        if (key.startsWith('thelxinoe-') && key !== CACHE)
          await caches.delete(key);
      }
      await self.clients.claim();
    })(),
  );
});
async function cached(path) {
  return (await caches.open(CACHE)).match(path);
}
self.addEventListener('fetch', (event) => {
  const { request } = event;
  const url = new URL(request.url);
  if (request.method !== 'GET' || url.origin !== self.location.origin) return;
  if (request.mode === 'navigate' && url.pathname === '/') {
    event.respondWith(
      fetch(request).then(
        // A proxy answers for a server that is down.
        async (response) =>
          ([502, 503, 504].includes(response.status) &&
            (await cached('/index.html'))) ||
          response,
        async () =>
          (await cached('/index.html')) ||
          (await cached('/offline.html')) ||
          Response.error(),
      ),
    );
    return;
  }
  if (precached.has(url.pathname) && url.pathname !== '/index.html')
    event.respondWith(
      cached(url.pathname).then((response) => response || fetch(request)),
    );
});
