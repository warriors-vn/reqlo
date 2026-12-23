// The CORS-bypass proxy's actual implementation, kept framework-free so it can
// run in two places from one source of truth: TanStack Start's server route
// (src/routes/api.proxy.ts) in dev and on Cloudflare, and the plain Node
// server the production Docker image runs (server/static-server.mjs). Nothing
// here touches the router, so neither host has to pull the other's runtime in.

import {
  CLIENT_INFO_HEADERS,
  encodeUpstreamHeaders,
  PROXIED_HEADER,
  PROXY_ERROR_HEADER,
  PROXY_FOLLOW_REDIRECTS_HEADER,
  PROXY_KEEP_HEADERS_HEADER,
  PROXY_TARGET_HEADER,
  UPSTREAM_HEADERS_HEADER,
} from "@/services/proxy-constants";

// Metadata about reqlo's own request to /api/proxy — meaningless (or a
// privacy leak) to forward on to an arbitrary third-party target.
const STRIPPED_REQUEST_HEADERS = [
  PROXY_TARGET_HEADER,
  PROXY_FOLLOW_REDIRECTS_HEADER,
  PROXY_KEEP_HEADERS_HEADER,
  "origin",
  "referer",
  "cookie",
  "host",
  "content-length",
];
// Hop-by-hop headers describing the transport between reqlo's server and the
// target — stale or wrong once re-wrapped in the response back to the
// browser. content-length is included because undici/fetch transparently
// decompresses a gzip/br body while leaving the original (compressed)
// Content-Length header untouched — forwarding it verbatim describes a body
// shorter than the one actually being sent, which a client can read as
// truncated or protocol-broken.
const STRIPPED_RESPONSE_HEADERS = [
  "content-encoding",
  "content-length",
  "transfer-encoding",
  "connection",
];

function buildForwardHeaders(incoming: Headers): Headers {
  const headers = new Headers(incoming);
  const keep = new Set((incoming.get(PROXY_KEEP_HEADERS_HEADER) ?? "").split(","));
  for (const name of STRIPPED_REQUEST_HEADERS) headers.delete(name);
  for (const name of CLIENT_INFO_HEADERS) if (!keep.has(name)) headers.delete(name);
  // Sec-* is reserved for the browser, so these only ever describe the hop to
  // reqlo (sec-fetch-site: same-origin, sec-ch-ua) and never the user's intent.
  for (const name of [...headers.keys()]) if (name.startsWith("sec-")) headers.delete(name);
  return headers;
}

/** Extracts the embedded IPv4 address from an IPv4-mapped IPv6 literal, in
 * either its dotted (`::ffff:127.0.0.1`) or all-hex (`::ffff:7f00:1`) form —
 * `new URL()` normalizes to the latter, so both need handling. Returns null
 * for anything else. */
function ipv4MappedToDotted(h: string): string | null {
  const dotted = h.match(/^::ffff:(\d{1,3}\.\d{1,3}\.\d{1,3}\.\d{1,3})$/);
  if (dotted) return dotted[1];
  const hex = h.match(/^::ffff:([0-9a-f]{1,4}):([0-9a-f]{1,4})$/);
  if (hex) {
    const hi = parseInt(hex[1], 16);
    const lo = parseInt(hex[2], 16);
    return `${hi >> 8}.${hi & 0xff}.${lo >> 8}.${lo & 0xff}`;
  }
  return null;
}

function isBlockedIpv4(h: string): boolean {
  const m = h.match(/^(\d{1,3})\.(\d{1,3})\.\d{1,3}\.\d{1,3}$/);
  if (!m) return false;
  const a = Number(m[1]);
  const b = Number(m[2]);
  if (a === 0) return true; // 0.0.0.0/8 ("this network")
  if (a === 127) return true; // 127.0.0.0/8
  if (a === 169 && b === 254) return true; // 169.254.0.0/16 (incl. cloud metadata)
  if (a === 10) return true; // 10.0.0.0/8
  if (a === 172 && b >= 16 && b <= 31) return true; // 172.16.0.0/12
  if (a === 192 && b === 168) return true; // 192.168.0.0/16
  if (a === 100 && b >= 64 && b <= 127) return true; // 100.64.0.0/10 (CGNAT: Tailscale, some VPCs)
  if (a === 198 && (b === 18 || b === 19)) return true; // 198.18.0.0/15 (benchmarking)
  return false;
}

/**
 * Whether to refuse loopback/private/link-local targets.
 *
 * Off by default, which is the opposite of a normal SSRF posture and is a
 * deliberate consequence of reqlo sending *every* request through this proxy
 * rather than only CORS-blocked ones. Pointing reqlo at `http://localhost:3000`
 * to poke the API you're building is the single most common thing anyone does
 * with it; blocking private targets by default would break exactly that, on a
 * tool whose whole premise is running on your own machine.
 *
 * A public deployment is the case where this matters — there, set
 * REQLO_BLOCK_PRIVATE_TARGETS=1 and the guard below comes back on. The
 * Sec-Fetch-Site check in handleProxyRequest is the defense that stays on
 * regardless, and it's the one that stops another site's script from using a
 * public reqlo as a free open proxy.
 *
 * Read per request rather than captured at module load so a test (or a
 * restarted container) can flip it without a rebuild.
 */
function blocksPrivateTargets(): boolean {
  return typeof process !== "undefined" && process.env?.REQLO_BLOCK_PRIVATE_TARGETS === "1";
}

/**
 * Recognizes loopback/private/link-local addresses by literal hostname match —
 * including 169.254.169.254, the cloud metadata endpoint cloud providers
 * expose to their VMs. A baseline SSRF check, not a complete one: it doesn't
 * resolve DNS first, so a hostname that only resolves to a private address at
 * request time (DNS rebinding) isn't caught.
 *
 * `new URL()` already normalizes unusual IPv4 encodings (decimal
 * `2130706433`, octal `0177.0.0.1`, hex `0x7f.0.0.1`, short `127.1`) down to
 * dotted-quad form before this ever sees them, so only that canonical form
 * needs handling here. IPv6 needs its own checks: `::1`/`::`,
 * `fe80::/10` (link-local), `fc00::/7` (unique-local), and IPv4-mapped
 * addresses (`::ffff:127.0.0.1` or its all-hex form `::ffff:7f00:1`), which
 * are unwrapped to their embedded IPv4 address and re-checked.
 */
export function isPrivateHost(hostname: string): boolean {
  // The trailing dot of a fully-qualified name ("localhost.") resolves to the
  // same place.
  const h = hostname
    .toLowerCase()
    .replace(/^\[|\]$/g, "")
    .replace(/\.$/, "");
  if (h === "localhost" || h.endsWith(".localhost")) return true;

  const mapped = ipv4MappedToDotted(h);
  if (mapped) return isBlockedIpv4(mapped);
  if (isBlockedIpv4(h)) return true;

  if (h === "::" || h === "::1") return true;
  if (/^fe[89ab][0-9a-f]:/.test(h)) return true; // fe80::/10
  if (/^f[cd][0-9a-f]{2}:/.test(h)) return true; // fc00::/7

  return false;
}

const DEFAULT_MAX_BODY_BYTES = 50 * 1024 * 1024;

/** REQLO_MAX_BODY_BYTES, or 50 MB. The body is buffered whole (see below), so
 * without a cap a public deployment can be made to hold whatever it's sent. */
function maxBodyBytes(): number {
  const raw = typeof process !== "undefined" ? process.env?.REQLO_MAX_BODY_BYTES : undefined;
  const parsed = raw ? Number(raw) : NaN;
  return Number.isFinite(parsed) && parsed > 0 ? Math.floor(parsed) : DEFAULT_MAX_BODY_BYTES;
}

class BodyTooLargeError extends Error {}

/** Reads the request body, giving up as soon as it passes `limit` — a declared
 * Content-Length is checked first, but it can be absent or wrong, so the count
 * is enforced while reading too. */
async function readBodyCapped(request: Request, limit: number): Promise<ArrayBuffer> {
  const declared = Number(request.headers.get("content-length"));
  if (Number.isFinite(declared) && declared > limit) throw new BodyTooLargeError();
  if (!request.body) return new ArrayBuffer(0);

  const reader = request.body.getReader();
  const chunks: Uint8Array[] = [];
  let total = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    total += value.byteLength;
    if (total > limit) {
      await reader.cancel().catch(() => {});
      throw new BodyTooLargeError();
    }
    chunks.push(value);
  }
  const out = new Uint8Array(total);
  let offset = 0;
  for (const chunk of chunks) {
    out.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return out.buffer;
}

function isBlockedHost(hostname: string): boolean {
  return blocksPrivateTargets() && isPrivateHost(hostname);
}

const REDIRECT_STATUSES = new Set([301, 302, 303, 307, 308]);
/** Matches what browsers allow before giving up on a redirect loop. */
const MAX_REDIRECTS = 20;

function proxyErrorResponse(status: number, message: string): Response {
  return new Response(JSON.stringify({ error: message }), {
    status,
    headers: {
      "content-type": "application/json",
      [PROXIED_HEADER]: "1",
      // Everything built here is reqlo's own answer, never the target's.
      [PROXY_ERROR_HEADER]: "1",
      "cache-control": "no-store",
    },
  });
}

const CONNECT_FAILURE_REASONS: Record<string, string> = {
  ENOTFOUND: "the host name couldn't be resolved (DNS lookup failed)",
  EAI_AGAIN: "the host name couldn't be resolved (DNS lookup timed out)",
  ECONNREFUSED: "the connection was refused — nothing is listening on that host and port",
  ECONNRESET: "the connection was reset by the other side",
  ETIMEDOUT: "the connection timed out",
  UND_ERR_CONNECT_TIMEOUT: "the connection timed out",
  EHOSTUNREACH: "the host is unreachable",
  ENETUNREACH: "the network is unreachable",
  UND_ERR_SOCKET: "the connection was closed before a response arrived",
};

/**
 * Why the upstream fetch failed, in words. Node's fetch reports every
 * connection-level failure as the same bare "fetch failed" and puts the
 * actual reason on `error.cause` — the code (ENOTFOUND, ECONNREFUSED, a TLS
 * certificate error) that is the one thing the user needs to see.
 */
function describeFetchFailure(error: unknown, target: URL): string {
  const message = error instanceof Error ? error.message : String(error);
  const cause = error instanceof Error ? (error.cause as unknown) : undefined;
  const code =
    cause && typeof cause === "object" && typeof (cause as { code?: unknown }).code === "string"
      ? (cause as { code: string }).code
      : "";
  const causeMessage = cause instanceof Error ? cause.message : "";

  const known = CONNECT_FAILURE_REASONS[code];
  if (known) return `Couldn't connect to ${target.host}: ${known} (${code}).`;
  if (/CERT|TLS|SSL|SELF_SIGNED|ALTNAME/i.test(code)) {
    return `Couldn't connect to ${target.host}: TLS certificate problem — ${causeMessage || code} (${code}).`;
  }
  const detail = causeMessage || message;
  return `Couldn't connect to ${target.host}: ${detail}${code ? ` (${code})` : ""}.`;
}

// Exported for direct unit testing of the SSRF guard and header handling —
// createFileRoute's own machinery isn't something a unit test should have to
// exercise to cover this.
export async function handleProxyRequest({ request }: { request: Request }): Promise<Response> {
  // A hostile page's own fetch()/XHR always carries this header, and it
  // can't be set or spoofed by page JavaScript — only the browser sets it.
  // Its absence (curl, older browsers) is left unblocked since there's no
  // reliable signal either way there; its presence with any value other
  // than "same-origin" means some OTHER origin's script is asking reqlo to
  // fetch on its behalf, which is exactly the "open proxy" abuse case this
  // guards against for a publicly deployed instance (see wrangler.jsonc).
  const fetchSite = request.headers.get("sec-fetch-site");
  if (fetchSite && fetchSite !== "same-origin") {
    return proxyErrorResponse(403, "This proxy only serves requests from reqlo's own page.");
  }

  const target = request.headers.get(PROXY_TARGET_HEADER);
  if (!target) return proxyErrorResponse(400, "Missing proxy target.");

  let targetUrl: URL;
  try {
    targetUrl = new URL(target);
  } catch {
    return proxyErrorResponse(400, "Invalid proxy target URL.");
  }
  if (targetUrl.protocol !== "http:" && targetUrl.protocol !== "https:") {
    return proxyErrorResponse(400, "Only http/https targets can be proxied.");
  }
  if (isBlockedHost(targetUrl.hostname)) {
    return proxyErrorResponse(
      400,
      "reqlo's proxy refuses to forward requests to private/internal network addresses.",
    );
  }

  const followRedirects = request.headers.get(PROXY_FOLLOW_REDIRECTS_HEADER) !== "0";
  const forwardHeaders = buildForwardHeaders(request.headers);

  // Buffered rather than streamed through (`request.body` + `duplex: "half"`,
  // which is what this did before it followed redirects): a stream can only be
  // consumed once, and a 307/308 has to re-send the same body to the new
  // location. Buffering costs memory proportional to the request body, which
  // for an API client is bounded by whatever the user is uploading.
  const hasBody = request.method !== "GET" && request.method !== "HEAD";
  let body: ArrayBuffer | undefined;
  if (hasBody) {
    const limit = maxBodyBytes();
    try {
      body = await readBodyCapped(request, limit);
    } catch (error) {
      if (error instanceof BodyTooLargeError) {
        return proxyErrorResponse(
          413,
          `The request body is larger than this server accepts (${Math.round(limit / (1024 * 1024))} MB). Raise REQLO_MAX_BODY_BYTES to allow more.`,
        );
      }
      const message = error instanceof Error ? error.message : String(error);
      return proxyErrorResponse(400, `Couldn't read the request body: ${message}`);
    }
  }

  let upstream: Response;
  let currentUrl = targetUrl;
  let method = request.method;
  let hop = 0;
  for (;;) {
    try {
      upstream = (await fetch(currentUrl, {
        method,
        headers: forwardHeaders,
        body,
        // "manual", never the fetch default of "follow": letting fetch follow
        // would take the redirect chain out of this function's hands, and the
        // isBlockedHost check above only ever saw the FIRST hop — a public
        // target that 302s to 169.254.169.254 or a Docker bridge IP would
        // sail straight past it. Following the chain here instead means every
        // hop gets validated below, exactly like the original target.
        redirect: "manual",
        // The browser hanging up (Cancel, or the request's own timeout) aborts
        // request.signal. Without forwarding it, the upstream call keeps
        // running — forever, for an SSE or long-poll target.
        signal: request.signal,
      } as RequestInit)) as Response;
    } catch (error) {
      return proxyErrorResponse(502, describeFetchFailure(error, currentUrl));
    }

    const location = REDIRECT_STATUSES.has(upstream.status)
      ? upstream.headers.get("location")
      : null;
    // Not following: the 3xx itself is the answer — its status and Location
    // header are exactly what someone testing a redirect came to see.
    if (!location || !followRedirects) break;

    if (hop >= MAX_REDIRECTS) {
      return proxyErrorResponse(502, `Too many redirects (stopped after ${MAX_REDIRECTS}).`);
    }
    hop += 1;

    let next: URL;
    try {
      next = new URL(location, currentUrl);
    } catch {
      return proxyErrorResponse(502, `Target redirected to an unparseable URL: ${location}`);
    }
    if (next.protocol !== "http:" && next.protocol !== "https:") {
      return proxyErrorResponse(502, `Target redirected to a non-http(s) URL: ${next.protocol}`);
    }
    if (isBlockedHost(next.hostname)) {
      return proxyErrorResponse(
        400,
        `Target redirected to a private/internal address (${next.hostname}), which reqlo's proxy refuses to follow.`,
      );
    }
    // Leaving the original origin means the original credentials shouldn't
    // follow — the same rule browsers apply to a cross-origin redirect.
    if (next.origin !== currentUrl.origin) forwardHeaders.delete("authorization");

    // Per the fetch spec's redirect handling: 303 always becomes a GET, and
    // 301/302 do too for a POST. The body goes with the method.
    if (
      upstream.status === 303 ||
      ((upstream.status === 301 || upstream.status === 302) && method.toUpperCase() === "POST")
    ) {
      method = "GET";
      body = undefined;
      forwardHeaders.delete("content-type");
    }

    // The intermediate response is never read — release it rather than
    // leaving a socket held open for the rest of the chain.
    await upstream.body?.cancel().catch(() => {});
    currentUrl = next;
  }

  const responseHeaders = new Headers(upstream.headers);
  for (const key of STRIPPED_RESPONSE_HEADERS) responseHeaders.delete(key);
  // The browser would apply the target's cookies to reqlo's own origin, where
  // they pile up and are never sent back to the target. They reach the user
  // through the encoded copy below instead.
  responseHeaders.delete("set-cookie");
  // Taken from the untouched upstream headers, before anything above was
  // stripped or anything below is added: this is what the response view shows.
  const upstreamHeaders = encodeUpstreamHeaders(upstream.headers);
  if (upstreamHeaders) responseHeaders.set(UPSTREAM_HEADERS_HEADER, upstreamHeaders);
  responseHeaders.set(PROXIED_HEADER, "1");
  // Every call here is semantically a fresh outbound send, even though the
  // outer URL is always the same "/api/proxy" — the real target lives in a
  // request header, which the browser's HTTP cache doesn't key on. Without
  // this, a second send to a different target can be served the first
  // target's cached response outright, with no network request at all.
  responseHeaders.set("cache-control", "no-store");

  return new Response(upstream.body, {
    status: upstream.status,
    statusText: upstream.statusText,
    headers: responseHeaders,
  });
}
