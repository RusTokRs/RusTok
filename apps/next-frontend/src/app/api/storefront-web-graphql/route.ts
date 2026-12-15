import { resolveStorefrontWebBinding, storefrontWebHeaders } from "@/shared/storefront/web-binding";

export const runtime = "nodejs";

const PRIVATE_HEADERS = { "Cache-Control": "private, no-store" };
const REQUEST_HEADERS = [
  "accept", "accept-language", "authorization", "content-type", "cookie", "origin",
] as const;
const RESPONSE_HEADERS = ["content-type", "retry-after", "www-authenticate", "x-request-id"] as const;

export async function POST(request: Request) {
  let binding;
  try {
    binding = resolveStorefrontWebBinding(request.headers.get("host"));
  } catch {
    return new Response(null, { status: 421, headers: PRIVATE_HEADERS });
  }
  if (!binding) return new Response(null, { status: 404, headers: PRIVATE_HEADERS });

  const site = request.headers.get("sec-fetch-site");
  const origin = request.headers.get("origin");
  try {
    if (site && site !== "same-origin" && site !== "none") throw new Error("Invalid fetch site");
    if (origin) {
      const url = new URL(origin);
      if (url.origin !== origin || !["http:", "https:"].includes(url.protocol) ||
          url.host !== request.headers.get("host")?.toLowerCase()) throw new Error("Invalid origin");
    }
  } catch {
    return new Response(null, { status: 403, headers: PRIVATE_HEADERS });
  }

  const headers = new Headers(storefrontWebHeaders(binding));
  for (const key of REQUEST_HEADERS) {
    const value = request.headers.get(key);
    if (value !== null) headers.set(key, value);
  }
  const init: RequestInit & { duplex: "half" } = {
    method: "POST", headers, body: request.body, duplex: "half",
    signal: request.signal, redirect: "error", cache: "no-store",
  };
  try {
    const upstream = await fetch(new URL("/api/graphql", binding.apiOrigin), init);
    const headers = new Headers(PRIVATE_HEADERS);
    for (const key of RESPONSE_HEADERS) {
      const value = upstream.headers.get(key);
      if (value !== null) headers.set(key, value);
    }
    // A response may establish several independent browser capabilities.
    for (const value of upstream.headers.getSetCookie()) headers.append("set-cookie", value);
    return new Response(upstream.body, { status: upstream.status, headers });
  } catch {
    return new Response(null, { status: 502, headers: PRIVATE_HEADERS });
  }
}
