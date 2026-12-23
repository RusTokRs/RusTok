import type { CreateStepInput, WorkflowStep } from '../api/workflows';

export const STEP_TYPES = [
  'CONDITION',
  'WAIT_FOR_SIGNAL',
  'DELAY',
  'EMIT_EVENT',
  'HTTP',
  'TRANSFORM'
] as const;

export const STEP_EXAMPLES: Record<
  (typeof STEP_TYPES)[number],
  Record<string, unknown>
> = {
  CONDITION: {
    field: 'payload.status',
    operator: 'eq',
    value: 'paid',
    stop_on_false: true
  },
  WAIT_FOR_SIGNAL: { signal: 'approval.received' },
  DELAY: { delay_ms: 1000 },
  EMIT_EVENT: { event_type: 'workflow.event.emitted' },
  HTTP: { method: 'GET', url: 'https://example.com/' },
  TRANSFORM: { from: '/payload/name', to: 'name' }
};

export type StepDraft = {
  id?: string;
  position: string;
  stepType: CreateStepInput['stepType'];
  config: string;
  onError: CreateStepInput['onError'];
  timeout: string;
};

export function stepDraft(
  steps: WorkflowStep[],
  step?: WorkflowStep
): StepDraft {
  const next = Math.max(0, ...steps.map((s) => s.position)) + 10;
  return {
    id: step?.id,
    position: step
      ? String(step.position)
      : next <= 2147483647
        ? String(next)
        : '',
    stepType: step?.stepType ?? 'CONDITION',
    config: JSON.stringify(step?.config ?? STEP_EXAMPLES.CONDITION, null, 2),
    onError: step?.onError ?? 'STOP',
    timeout: step?.timeoutMs == null ? '' : String(step.timeoutMs)
  };
}

type StepResult =
  | { ok: true; input: CreateStepInput }
  | {
      ok: false;
      error:
        'invalidStep' | 'invalidPosition' | 'invalidTimeout' | 'invalidConfig';
    };

const integer = (value: unknown, min: number, max: number): boolean =>
  typeof value === 'number' &&
  Number.isInteger(value) &&
  value >= min &&
  value <= max;
const signal = (value: unknown) =>
  typeof value === 'string' &&
  value.length <= 128 &&
  /^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)*$/.test(value);

export function scenarioStepInput(
  draft: StepDraft,
  steps: WorkflowStep[],
  cron: boolean
): StepResult {
  if (
    !STEP_TYPES.some((kind) => kind === draft.stepType) ||
    !['STOP', 'SKIP', 'RETRY'].includes(draft.onError) ||
    (draft.stepType === 'WAIT_FOR_SIGNAL' && (cron || draft.onError !== 'STOP'))
  )
    return { ok: false, error: 'invalidStep' };
  const position = Number(draft.position);
  if (
    !/^-?\d+$/.test(draft.position.trim()) ||
    !integer(position, -2147483648, 2147483647) ||
    steps.some((step) => step.id !== draft.id && step.position === position)
  )
    return { ok: false, error: 'invalidPosition' };
  const timeoutMs = draft.timeout.trim() ? Number(draft.timeout) : undefined;
  if (
    timeoutMs !== undefined &&
    (!/^\d+$/.test(draft.timeout.trim()) || !integer(timeoutMs, 1, 3600000))
  )
    return { ok: false, error: 'invalidTimeout' };
  let config: Record<string, unknown>;
  try {
    config = JSON.parse(draft.config);
    if (!config || Array.isArray(config) || typeof config !== 'object')
      throw new Error();
  } catch {
    return { ok: false, error: 'invalidConfig' };
  }
  let valid = true;
  switch (draft.stepType) {
    case 'CONDITION': {
      const op = config.operator === undefined ? 'eq' : config.operator;
      valid =
        typeof config.field === 'string' &&
        !!config.field.trim() &&
        typeof op === 'string' &&
        (['exists', 'not_exists'].includes(op) ||
          (['eq', 'equals', '==', 'ne', 'not_equals', '!='].includes(op) &&
            'value' in config));
      break;
    }
    case 'WAIT_FOR_SIGNAL':
      valid = signal(config.signal);
      break;
    case 'DELAY':
      valid =
        'delay_ms' in config
          ? !('duration_seconds' in config) &&
            integer(config.delay_ms, 0, cron ? 60000 : 31536000000)
          : integer(config.duration_seconds, 0, cron ? 60 : 31536000);
      break;
    case 'EMIT_EVENT':
      valid = config.event_type === undefined || signal(config.event_type);
      break;
    case 'HTTP': {
      const method = config.method === undefined ? 'POST' : config.method;
      valid =
        typeof config.url === 'string' &&
        /^https?:\/\//i.test(config.url) &&
        typeof method === 'string' &&
        ['GET', 'POST', 'PUT', 'PATCH', 'DELETE'].includes(
          method.toUpperCase()
        ) &&
        !(method.toUpperCase() === 'GET' && 'body' in config) &&
        (config.timeout_secs === undefined ||
          integer(config.timeout_secs, 1, 60));
      break;
    }
    case 'TRANSFORM':
      valid =
        typeof config.from === 'string' &&
        config.from.startsWith('/') &&
        typeof config.to === 'string' &&
        /^[a-zA-Z0-9_]{1,64}$/.test(config.to);
      break;
  }
  if (draft.onError === 'RETRY') {
    valid &&=
      (config.max_retries === undefined ||
        integer(config.max_retries, 0, 10)) &&
      (config.retry_base_ms === undefined ||
        integer(config.retry_base_ms, 0, 300000));
  }
  if (!valid) return { ok: false, error: 'invalidConfig' };
  return {
    ok: true,
    input: {
      position,
      stepType: draft.stepType,
      onError: draft.onError,
      config,
      timeoutMs
    }
  };
}
