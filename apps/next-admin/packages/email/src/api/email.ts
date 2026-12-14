import { graphqlRequest } from '@/lib/graphql';

export interface GqlOpts {
  expectedSessionId?: string | null;
  tenantSlug?: string | null;
  tenantId?: string | null;
}

// ---------- Types ----------

export interface EmailSettings {
  enabled: boolean;
  provider: string;
  from: string;
  resetBaseUrl: string | null;
  smtpHost: string;
  smtpPort: number;
  smtpUsername: string;
}

// ---------- GraphQL ----------

export const PLATFORM_SETTINGS_QUERY = `
query PlatformSettings($category: String!) {
  platformSettings(category: $category) {
    category
    settings
    schemaVersion
  }
}
`;

export interface EmailSettingsSnapshot {
  settings: EmailSettings;
  schemaVersion: number;
}

interface PlatformSettingsResponse {
  platformSettings: {
    category: string;
    settings: string;
    schemaVersion: number;
  };
}

function objectValue(value: unknown): Record<string, unknown> {
  if (!value || typeof value !== 'object' || Array.isArray(value)) {
    throw new TypeError('Invalid email settings document');
  }
  return value as Record<string, unknown>;
}

function field<T extends string | number | boolean>(
  example: T,
  value: unknown
): T {
  if (typeof value !== typeof example) {
    throw new TypeError('Invalid email settings field');
  }
  return value as T;
}

function parseEmailSettings(document: string): EmailSettings {
  const root = objectValue(JSON.parse(document));
  const smtp = objectValue(root.smtp);
  const result = {
    enabled: field(false, root.enabled),
    provider: field('', root.provider),
    from: field('', root.from),
    resetBaseUrl:
      root.reset_base_url === null ? null : field('', root.reset_base_url),
    smtpHost: field('', smtp.host),
    smtpPort: field(0, smtp.port),
    smtpUsername: field('', smtp.username)
  };
  if (
    !['smtp', 'none'].includes(result.provider) ||
    !Number.isInteger(result.smtpPort) ||
    result.smtpPort < 0 ||
    result.smtpPort > 65535
  ) {
    throw new TypeError('Invalid email settings provider or port');
  }
  return result;
}

// ---------- API functions ----------

export async function getEmailSettings(
  opts: GqlOpts = {}
): Promise<EmailSettingsSnapshot> {
  const data = await graphqlRequest<
    { category: string },
    PlatformSettingsResponse
  >(
    PLATFORM_SETTINGS_QUERY,
    { category: 'email' },
    undefined,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );

  const schemaVersion = data.platformSettings.schemaVersion;
  if (!Number.isInteger(schemaVersion) || schemaVersion < 0) {
    throw new TypeError(
      'Platform settings response is missing a valid schema version'
    );
  }
  if (data.platformSettings.category !== 'email') {
    throw new TypeError('Unexpected platform settings category');
  }
  return {
    settings: parseEmailSettings(data.platformSettings.settings),
    schemaVersion
  };
}
