/** The deployment allowlist admits hosts, while Channels owns all target routing. */
export type StorefrontWebBinding = { host: string; apiOrigin: string; tenant: string };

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

function configuredWebHosts(env: NodeJS.ProcessEnv): string[] | undefined {
  const raw = env.RUSTOK_STOREFRONT_WEB_HOSTS;
  if (raw === undefined) return undefined;
  const hosts = raw.split(",").map((entry) => {
    const host = normalizeDomain(entry.trim());
    if (!host) throw new Error("Invalid storefront Web host configuration.");
    return host;
  });
  return [...new Set(hosts)];
}

/** I18n and Web routing must not admit different domains on a multi-Web host. */
export function storefrontTrustedHostNames(env = process.env): string[] | undefined {
  const webHosts = configuredWebHosts(env);
  if (webHosts) return webHosts;

  const explicit = env.RUSTOK_STOREFRONT_TRUSTED_HOSTS;
  if (explicit !== undefined) {
    const hosts = explicit.split(",").map((entry) => entry.trim());
    if (hosts.some((entry) => !entry || entry.includes("*"))) {
      throw new Error("Storefront trusted hosts must be exact host names or authorities.");
    }
    return hosts;
  }

  const configuredUrl = env.NEXT_PUBLIC_SITE_URL ?? env.NEXT_PUBLIC_STOREFRONT_URL;
  if (configuredUrl === undefined) return undefined;
  const site = new URL(configuredUrl);
  if ((site.protocol !== "http:" && site.protocol !== "https:") ||
      !site.host || site.host.includes("*") || site.username || site.password) {
    throw new Error("The storefront URL must supply a public HTTP(S) host.");
  }
  return [site.host];
}

/** Null means the opt-in is unset. Invalid configuration or request cannot fall back. */
export function resolveStorefrontWebBinding(authority: string | null): StorefrontWebBinding | null {
  const hosts = configuredWebHosts(process.env);
  if (!hosts) return null;
  const tenant = process.env.NEXT_PUBLIC_TENANT_SLUG;
  const api = process.env.RUSTOK_API_URL;
  if (!api || !tenant || !/^[a-z0-9][a-z0-9-]{0,62}$/.test(tenant)) {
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
