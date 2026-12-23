type TriggerFields = {
  triggerType: 'manual' | 'event' | 'cron' | 'webhook';
  triggerEventType?: string;
  triggerCron?: string;
  webhookSlug?: string;
  webhookSecret?: string;
};

type Existing = {
  triggerConfig: Record<string, unknown>;
  webhookSlug: string | null;
};

type TriggerInput = {
  triggerConfig: Record<string, unknown>;
  webhookSlug?: string;
  webhookSecret?: string;
};

type TriggerResult =
  | { ok: true; input: TriggerInput }
  | { ok: false; error: 'eventRequired' | 'cronRequired' | 'slugRequired' | 'secretRequired' | 'secretLength' };

export function scenarioTriggerInput(
  values: TriggerFields,
  existing?: Existing
): TriggerResult {
  const type = values.triggerType;
  const triggerConfig = {
    ...(existing?.triggerConfig.type === type ? existing.triggerConfig : {}),
    type
  };
  const input: TriggerInput = { triggerConfig };
  if (type === 'event') {
    const eventType = values.triggerEventType?.trim();
    if (!eventType) return { ok: false, error: 'eventRequired' };
    input.triggerConfig.event_type = eventType;
  } else if (type === 'cron') {
    const expression = values.triggerCron?.trim();
    if (!expression) return { ok: false, error: 'cronRequired' };
    input.triggerConfig.expression = expression;
  } else if (type === 'webhook') {
    const slug = values.webhookSlug?.trim();
    if (!slug) return { ok: false, error: 'slugRequired' };
    const secret = values.webhookSecret ?? '';
    if (!secret && slug !== existing?.webhookSlug)
      return { ok: false, error: 'secretRequired' };
    if (secret) {
      const bytes = new TextEncoder().encode(secret).length;
      if (bytes < 32 || bytes > 128)
        return { ok: false, error: 'secretLength' };
      input.webhookSecret = secret;
    }
    input.webhookSlug = slug;
  }
  // Unlike omission, sending both empty strings revokes the signed ingress.
  if (type !== 'webhook' && existing?.webhookSlug) {
    input.webhookSlug = '';
    input.webhookSecret = '';
  }
  return { ok: true, input };
}
