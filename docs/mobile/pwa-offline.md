# QIDI Code PWA Offline Contract

Status: P0 mobile web contract

Audit baseline: QIDI Code full-test audit, 2026-11-29

Companion contracts: [Release contract](../ops/release-contract.md), [CLI contract](../ops/cli-contract.md)

This contract defines the minimum service-worker and offline-shell behavior for the QIDI Code mobile web client. It is a contract, not a claim that the current tree already implements it.

## Decisions frozen by user approval on 2026-11-29

- A service worker is required for PWA installation and offline-shell support.
- Navigation is network-first.
- Static assets use a versioned cache.
- API, authentication, and WebSocket data are never cached.
- Secure-context and `file://` behavior are explicit.
- Update and rollback are atomic and preserve the last known-good shell.
- Android WebView behavior is unaffected.

## 1. Installability and offline shell

The mobile web client must ship and register a same-origin service worker. The canonical source is `mobile/sw.js`, served from the mobile web origin as `/sw.js`. If the application is deployed below a subpath, the response must declare a scope that covers the application.

A release is not PWA-installable until all of the following are true:

- the web manifest, start URL, scope, and icons are valid;
- the service worker script is reachable and installs successfully;
- the service worker controls the application page after activation;
- the static application shell can be loaded once without a network connection;
- no API, authentication, or WebSocket data is present in any service-worker cache.

Offline support begins only after one successful online load has installed and activated the service worker and populated the shell cache. The first visit itself requires network access.

## 2. Secure context and `file://` behavior

| Context | Service worker | Required behavior |
|---|---|---|
| HTTPS origin | Supported | Register normally and enable PWA/offline shell |
| `http://localhost` or loopback development origin | Supported as a secure context | Enable for local development and tests |
| Insecure HTTP LAN origin | Unavailable | Do not attempt registration; app may run online but must not claim PWA/offline support |
| `file://` | Unavailable | Do not attempt registration; do not block application startup |
| Android WebView loading packaged `file:///android_asset/...` | Unavailable/unsupported for this contract | Load packaged assets directly; do not register or depend on a service worker |

Registration must be feature-detected with both `window.isSecureContext` and `'serviceWorker' in navigator`, and must be skipped for `file:` pages. Unsupported registration is non-fatal and must not produce an uncaught exception or prevent the client from connecting to `agent serve`.

## 3. Cache policy

The service worker uses a default-deny policy: only requests that match an explicit rule below may be stored. Cache API entries include the `Request` as key metadata, so URL, method, headers, credentials mode, and other request metadata must be safe before any `cache.put` call.

All cached requests must be same-origin, credential-free `GET` requests. The service worker must not cache:

- any request with an `Authorization`, `Cookie`, or `Proxy-Authorization` header, compared case-insensitively;
- any request with a URL containing userinfo, or a query string or fragment containing credentials, tokens, signed data, or secrets, including parameters named `access_token`, `refresh_token`, `id_token`, `token`, `api_key`, `apikey`, `code`, `session`, `sessionid`, `auth`, `signature`, `sig`, `password`, or `secret`;
- any request whose `credentials` mode is not `omit`;
- API responses, including `/api/*` and any route designated as dynamic by the server;
- authentication, authorization, login, logout, OAuth, token, or session endpoints;
- WebSocket traffic or HTTP Upgrade requests;
- POST, PUT, PATCH, DELETE, or other non-GET requests;
- cross-origin responses;
- responses marked `no-store` or `private`;
- responses with `Set-Cookie` or credential-bearing response headers;
- error responses or partial-content responses;
- request/response bodies containing credentials, prompts, session data, or user content.

Sensitive route prefixes include `/api`, `/auth`, `/login`, `/logout`, `/oauth`, `/token`, and `/session`. Server configuration may add more deny rules, but it may not remove these classes from the deny policy. Static-cache manifest entries must be same-origin URLs with no userinfo, query, or fragment; a request that does not exactly match such an entry is ineligible for static caching.

### 3.1 Navigation: network-first

For in-scope navigation requests:

1. Try the network first.
2. If the network returns a successful, cacheable HTML shell response, update the cached shell and return the fresh response.
3. If the network fails or times out, return the cached application shell.
4. If no cached shell exists, return a deterministic offline error page or an offline response that explains the first-load requirement.

HTTP error statuses such as 404 or 500 are not treated as successful shell responses and must not be masked by stale HTML. Only network failure or timeout triggers offline fallback.

The shell response must be static and free of user-specific data before it is eligible for caching. Service-worker-initiated shell probes and navigation fetches used to populate or refresh the cache must use `credentials: "omit"` and `cache: "no-store"`. If an incoming navigation request carries credentials or a credential-bearing URL, it must be passed through to the network without being written to Cache Storage.

### 3.2 Static assets: versioned cache

Static assets are stored in a cache whose name includes the release/build identity, for example:

```text
qidi-shell-<build-id>
```

The build produces an explicit static-asset manifest. Only same-origin, credential-free, versioned assets listed in that manifest may be precached or served from the static cache. All service-worker fetches for precaching, probing, or revalidation must use `credentials: "omit"` and `cache: "no-store"`; this fetch option bypasses the browser HTTP cache and does not make a response eligible for Cache Storage. Responses carrying `Cache-Control: no-store` or `private` remain ineligible.

- Content-hashed or otherwise immutable assets may use cache-first delivery.
- Unhashed mutable assets must be revalidated and must not be treated as immutable.
- HTML navigation documents follow the network-first rule above rather than the immutable-asset rule.
- A new build uses a new cache name and never mutates a previous build's cache in place.

### 3.3 Cache API request metadata

Cache Storage persists the `Request` object as part of the cache key. The service worker must therefore sanitize or reject request metadata before every `cache.put`; deleting a response body, setting `Vary`, or removing a header from the response does not sanitize the stored request.

Before `cache.put`, the service worker must:

1. reject any request matching the deny rules in §3;
2. require an exact same-origin `GET` URL match from the versioned static-asset manifest, with no userinfo, query, fragment, or credentials;
3. construct a new sanitized `Request` containing only the allowed method, URL, and explicitly required non-sensitive headers, with `credentials: "omit"`; the original request must never be stored when it carried credentials or sensitive metadata;
4. reject credential-bearing response headers, including `Set-Cookie`, and store only a response that is independently eligible under §3;
5. use the same sanitized request as the key for `cache.match` and `cache.put`.

If sensitive metadata cannot be removed without changing the manifest identity, or if the service worker cannot prove the request is credential-free, it must not cache the request.

## 4. Service-worker lifecycle, updates, and rollback

### 4.1 Install and activate

- Installation precaches the complete static shell for one build identity.
- Any missing or invalid required asset fails installation; a partial shell must not activate.
- Activation is atomic from the application's perspective: the new shell is usable before old caches become eligible for cleanup.
- `skipWaiting` must not be used to activate a build before its required shell assets are fully cached and validated.
- `clients.claim` may be used only after successful activation of a complete build.

### 4.2 Updates

- The browser checks for an updated service worker through the normal registration lifecycle.
- A new service worker may download and cache in the background without interrupting open clients.
- Open clients remain on the known-good shell until they reload or are explicitly moved to the new version.
- The update UI, if present, must describe the action accurately and must not claim that an update is active before activation.
- A failed download, precache, or activation leaves the previous service worker and shell in control.

### 4.3 Cleanup and rollback

- Obsolete caches are deleted only after the replacement shell is active and usable.
- The immediately previous known-good shell is retained for rollback until the replacement release is accepted.
- Rollback is a release action: republish the last-known-good versioned assets and service worker through the normal update path.
- A rollback must not edit an existing version cache in place, delete user data, or require clearing site data.
- If a newly activated build is found defective, release operations must be able to restore the previous known-good shell without changing API/auth caching policy.

## 5. Android WebView boundary

The Android application packages the mobile web assets and loads them from `file:///android_asset/...`. Those assets must continue to work without service-worker support.

- WebView startup must not wait for `serviceWorker.ready`.
- Registration code must skip `file:` pages.
- The Android shell must not depend on Cache API contents for its bundled HTML, CSS, JavaScript, or icons.
- PWA install/offline-shell guarantees apply to the browser PWA, not to native WebView behavior.
- Existing Android networking, debug cleartext, and release security settings remain governed by the Android release contract.

## 6. Minimum acceptance checks

Release gate G5 must verify at least:

1. `mobile/sw.js` exists, is served with a JavaScript content type, and registers successfully on HTTPS/localhost.
2. The service worker controls the page after activation.
3. With the network disabled after first load, an in-scope navigation reload displays the offline shell.
4. With the network available, navigation returns fresh HTML rather than stale cached HTML.
5. Static assets are served from a build-versioned cache and a new build does not reuse the old cache name.
6. API/auth/WebSocket requests are never written to Cache Storage, including when the server sends cacheable headers.
7. Missing or corrupt required assets cause installation to fail without replacing the active shell.
8. A failed update leaves the previous shell operational.
9. Rollback restores the previous known-good shell without clearing site data.
10. `file://` and Android WebView loads do not attempt registration and still start normally.
11. Insecure HTTP origins fail gracefully without claiming installability or offline support.
12. Requests carrying `Authorization`, `Cookie`, or `Proxy-Authorization` headers never create Cache Storage entries, even when the server returns cacheable headers.
13. Requests with credential-bearing URLs or query strings never persist the credential: tests use unique sentinel tokens and enumerate every Cache Storage key, request URL, request header, response header, and response body to prove the sentinel is absent.
14. Non-GET and cross-origin requests never create Cache Storage entries.
15. WebSocket, HTTP Upgrade, and API traffic never create Cache Storage entries or reach `cache.put`, including when a test server returns cacheable headers.
16. Service-worker probe, precache, revalidation, and shell-navigation fetches use `credentials: "omit"` and `cache: "no-store"`; a direct test of the cache helper proves that a sensitive `Request` is rejected or replaced by a sanitized manifest request before `cache.put`.

## External ownership TBDs

Production CDN cache headers, purge propagation time, and the operational rollback-retention window require release-operations ownership. Those values may tune delivery but must not weaken the no-cache rules for API/auth/WebSocket data or the atomic-update requirements above.

## Non-goals

- This contract does not provide offline model inference or offline agent execution.
- It does not cache prompts, responses, sessions, credentials, or other user data for later replay.
- It does not add Background Sync, periodic sync, push delivery, or offline write queues.
- It does not make `file://` pages installable PWAs.
- It does not add service-worker support to Android WebView.
- It does not change the Android network-security configuration or the `agent serve` protocol.
