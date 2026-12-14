/** The deployment allowlist admits hosts, while Channels owns all target routing. */
export type StorefrontWebBinding = { host: string; apiOrigin: string; tenant: string };
export const GRAPHQL_WEB_BRIDGE_PATH = "/api/storefront-web-graphql";

const REQUIRED_WEB_HOST = "x-rustok-required-web-host";
const LABEL = /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/;

function normalizeDomain(host: string): string | null {
  const normalized = host.toLowerCase();
  return normalized.length <= 253 && normalized.split(".").every((label) => LABEL.test(label))
    ? normalized : null;
}

function normalizeAuthority(authority: string | null): string | null {
  if (!authority) return null;
  const match = /^([a-z0-9.-]+)(?::([0-9]{1,5}))?$/i.exec(authority);
  if (!match || (match[2] && (+match[2] < 1 || +match[2] > 65535))) return null;
  return normalizeDomain(match[1]);
}

export function storefrontWebDomainsConfigured(): boolean {
  return process.env.RUSTOK_STOREFRONT_WEB_HOSTS !== undefined;
}

/** Null means the opt-in is unset. Invalid configuration or request cannot fall back. */
export function resolveStorefrontWebBinding(authority: string | null): StorefrontWebBinding | null {
  const raw = process.env.RUSTOK_STOREFRONT_WEB_HOSTS;
  if (raw === undefined) return null;
  const hosts = raw.split(",").map((entry) => normalizeDomain(entry.trim()));
  const tenant = process.env.NEXT_PUBLIC_TENANT_SLUG;
  const api = process.env.RUSTOK_API_URL;
  if (hosts.some((entry) => !entry) || !api || !tenant ||
      !/^[a-z0-9][a-z0-9-]{0,62}$/.test(tenant)) {
    throw new Error("Invalid storefront Web host configuration.");
  }
  const upstream = new URL(api);
  if (!["http:", "https:"].includes(upstream.protocol) || upstream.username ||
      upstream.password || upstream.pathname !== "/" || upstream.search || upstream.hash) {
    throw new Error("Storefront Web hosts require a fixed API origin.");
  }
  const host = normalizeAuthority(authority);
  if (!host || !hosts.includes(host)) {
    throw new Error("Storefront Web host is not admitted.");
  }
  return { host, apiOrigin: upstream.origin, tenant };
}

/** Only called after admission on the server. Never read browser forwarding headers. */
export function storefrontWebHeaders(binding: StorefrontWebBinding): Record<string, string> {
  return {
    "X-Tenant-Slug": binding.tenant,
    "X-Forwarded-Host": binding.host,
    [REQUIRED_WEB_HOST]: binding.host,
  };
}
