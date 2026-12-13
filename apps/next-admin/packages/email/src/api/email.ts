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
  resetBaseUrl: string;
  smtpHost: string;
  smtpPort: number;
  smtpUsername: string;
}

export type EmailSettingsInput = EmailSettings;

export const DEFAULT_EMAIL_SETTINGS: EmailSettings = {
  enabled: false,
  provider: 'smtp',
  from: 'noreply@example.com',
  resetBaseUrl: 'https://example.com',
  smtpHost: '',
  smtpPort: 587,
  smtpUsername: ''
};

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

export const UPDATE_PLATFORM_SETTINGS_MUTATION = `
mutation UpdatePlatformSettings($input: UpdatePlatformSettingsInput!) {
  updatePlatformSettings(input: $input) {
    success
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

interface UpdateSettingsResponse {
  updatePlatformSettings: {
    success: boolean;
    category: string;
    settings: string;
    schemaVersion: number;
  };
}

// Decode the owner document explicitly. Deployment defaults are nested SMTP
// settings; historical tenant documents may still contain the known flat keys.
// Never retain arbitrary response fields or substitute defaults for corrupt JSON.
function objectValue(value: unknown): Record<string, unknown> {
  if (!value || typeof value !== 'object' || Array.isArray(value)) {
    throw new TypeError('Invalid email settings document');
  }
  return value as Record<string, unknown>;
}

function field<T extends string | number | boolean>(
  fallback: T,
  ...values: unknown[]
): T {
  const value = values.find((candidate) => candidate !== undefined);
  if (value === undefined) return fallback;
  if (typeof value !== typeof fallback) {
    throw new TypeError('Invalid email settings field');
  }
  return value as T;
}

function parseEmailSettings(document: string): EmailSettings {
  const root = objectValue(JSON.parse(document));
  const smtp = root.smtp === undefined ? {} : objectValue(root.smtp);
  const defaults = DEFAULT_EMAIL_SETTINGS;
  const result = {
    enabled: field(defaults.enabled, root.enabled),
    provider: field(defaults.provider, root.provider),
    from: field(defaults.from, root.from, root.from_address),
    resetBaseUrl: field(defaults.resetBaseUrl, root.reset_base_url, root.resetBaseUrl),
    smtpHost: field(defaults.smtpHost, smtp.host, root.smtp_host, root.smtpHost),
    smtpPort: field(defaults.smtpPort, smtp.port, root.smtp_port, root.smtpPort),
    smtpUsername: field(defaults.smtpUsername, smtp.username, root.smtp_username, root.smtpUsername)
  };
  if (!['smtp', 'none'].includes(result.provider) ||
      !Number.isInteger(result.smtpPort) ||
      result.smtpPort < 1 || result.smtpPort > 65535) {
    throw new TypeError('Invalid email settings provider or port');
  }
  return result;
}

function settingsDocument(settings: EmailSettingsInput) {
  return {
    enabled: settings.enabled,
    provider: settings.provider,
    from: settings.from,
    reset_base_url: settings.resetBaseUrl,
    smtp: {
      host: settings.smtpHost,
      port: settings.smtpPort,
      username: settings.smtpUsername
    }
  };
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

export async function updateEmailSettings(
  settings: EmailSettingsInput,
  expectedSchemaVersion: number,
  opts: GqlOpts = {}
): Promise<EmailSettingsSnapshot> {
  const data = await graphqlRequest<
    {
      input: {
        category: string;
        settings: string;
        expectedSchemaVersion: number;
      };
    },
    UpdateSettingsResponse
  >(
    UPDATE_PLATFORM_SETTINGS_MUTATION,
    {
      input: {
        category: 'email',
        settings: JSON.stringify(settingsDocument(settings)),
        expectedSchemaVersion
      }
    },
    undefined,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );

  const schemaVersion = data.updatePlatformSettings.schemaVersion;
  if (!Number.isInteger(schemaVersion) || schemaVersion < 0) {
    throw new TypeError(
      'Platform settings response is missing a valid schema version'
    );
  }
  if (!data.updatePlatformSettings.success || data.updatePlatformSettings.category !== 'email') {
    throw new Error('Email settings were not saved');
  }
  return {
    settings: parseEmailSettings(data.updatePlatformSettings.settings),
    schemaVersion
  };
}
