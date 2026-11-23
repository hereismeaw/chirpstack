/*
 * Minimal service worker for the installable (PWA) console on iOS and Android.
 *
 * - Network-first for the app shell and static assets, so a new ChirpStack
 *   release is picked up immediately when online; the cached copy is only used
 *   when the network is unavailable.
 * - API traffic (gRPC-web POSTs, /api/*, auth callbacks) is never intercepted
 *   or cached.
 */
const CACHE = "chirpstack-shell-v1";

self.addEventListener("install", () => {
  self.skipWaiting();
});

self.addEventListener("activate", event => {
  event.waitUntil(
    caches
      .keys()
      .then(keys => Promise.all(keys.filter(k => k !== CACHE).map(k => caches.delete(k))))
      .then(() => self.clients.claim()),
  );
});

function isCacheable(request, url) {
  if (request.method !== "GET" || url.origin !== self.location.origin) {
    return false;
  }
  if (url.pathname.startsWith("/api") || url.pathname.startsWith("/auth")) {
    return false;
  }
  if (request.headers.get("content-type")?.startsWith("application/grpc")) {
    return false;
  }
  return (
    request.mode === "navigate" ||
    url.pathname.startsWith("/assets/") ||
    url.pathname.startsWith("/pwa/") ||
    /\.(png|svg|ico|json)$/.test(url.pathname)
  );
}

self.addEventListener("fetch", event => {
  const request = event.request;
  const url = new URL(request.url);
  if (!isCacheable(request, url)) {
    return;
  }

  event.respondWith(
    fetch(request)
      .then(response => {
        if (response.ok) {
          const copy = response.clone();
          caches.open(CACHE).then(cache => cache.put(request.mode === "navigate" ? "/" : request, copy));
        }
        return response;
      })
      .catch(() => caches.match(request.mode === "navigate" ? "/" : request).then(r => r || Response.error())),
  );
});
