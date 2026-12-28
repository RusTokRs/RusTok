import type { ScheduleChange, ScheduleSettings } from '../api/backup';

export interface ScheduleDraft {
  enabled: boolean;
  firstDueUtc: string;
  interval: string;
  vaultId: string;
}

export function scheduleDraft(settings: ScheduleSettings): ScheduleDraft {
  const schedule = settings.schedule;
  return {
    enabled: schedule?.enabled ?? false,
    firstDueUtc: new Date(
      Number(
        schedule?.firstDueEpoch ??
          Math.min(Number(settings.observedEpoch) + 3600, 253402300799)
      ) * 1000
    )
      .toISOString()
      .slice(0, 19),
    interval: String(schedule?.intervalHours ?? 24),
    vaultId:
      schedule?.vaultId ??
      (settings.enrolledVaultIds.length === 1
        ? settings.enrolledVaultIds[0]
        : '')
  };
}

export function reviewedChange(
  settings: ScheduleSettings,
  draft: ScheduleDraft,
  requestId: string
): ScheduleChange | null {
  const normalized =
    draft.firstDueUtc.length === 16
      ? draft.firstDueUtc + ':00'
      : draft.firstDueUtc;
  if (!/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}$/.test(normalized)) return null;
  const ms = Date.parse(normalized + 'Z');
  if (
    !Number.isFinite(ms) ||
    ms < 1000 ||
    new Date(ms).toISOString().slice(0, 19) !== normalized
  )
    return null;
  const epoch = ms / 1000;
  const interval = Number(draft.interval);
  if (
    !/^[1-9][0-9]{0,2}$/.test(draft.interval) ||
    interval > 168 ||
    (draft.enabled && epoch <= Number(settings.observedEpoch)) ||
    !settings.enrolledVaultIds.includes(draft.vaultId)
  )
    return null;
  return {
    requestId,
    expectedRevision: settings.schedule?.revision ?? '0',
    enabled: draft.enabled,
    firstDueEpoch: String(epoch),
    intervalHours: interval,
    vaultId: draft.vaultId
  };
}

export function draftFromChange(request: ScheduleChange): ScheduleDraft {
  return {
    enabled: request.enabled,
    firstDueUtc: new Date(Number(request.firstDueEpoch) * 1000)
      .toISOString()
      .slice(0, 19),
    interval: String(request.intervalHours),
    vaultId: request.vaultId
  };
}
