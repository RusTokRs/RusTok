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

export const EMAIL_ADMIN_SETTINGS_QUERY = `
query EmailAdminSettings {
  emailAdminSettings {
    schemaVersion
    settings {
      enabled
      provider
      from
      resetBaseUrl
      smtp { host port username }
    }
  }
}
`;

export interface EmailSettingsSnapshot {
  settings: EmailSettings;
  schemaVersion: number;
}

interface EmailAdminSettingsResponse {
  emailAdminSettings: unknown;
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

function parseEmailSettings(document: unknown): EmailSettings {
  const root = objectValue(document);
  const smtp = objectValue(root.smtp);
  const result = {
    enabled: field(false, root.enabled),
    provider: field('', root.provider),
    from: field('', root.from),
    resetBaseUrl:
      root.resetBaseUrl === null ? null : field('', root.resetBaseUrl),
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
    Record<string, never>,
    EmailAdminSettingsResponse
  >(
    EMAIL_ADMIN_SETTINGS_QUERY,
    {},
    undefined,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );

  const snapshot = objectValue(data.emailAdminSettings);
  if (snapshot.schemaVersion !== 0) {
    throw new TypeError('Invalid Email deployment settings schema version');
  }
  return { settings: parseEmailSettings(snapshot.settings), schemaVersion: 0 };
}
