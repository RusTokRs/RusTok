'use client';

import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState
} from 'react';
import { toast } from '@/shared/ui/toast/store';
import { useTranslations } from '@rustok/next-fluent/client';
import {
  compensateFailedModuleOperation,
  listFailedModuleOperationRecoveryPlans,
  listTenantModules,
  retryFailedModuleOperationPostHook,
  type GqlOpts,
  type ModuleOperationRecoveryPlan
} from '@/shared/api/modules';
import { parseSettingsObject } from './module-settings-json';
import type {
  BeginWorkspaceWrite,
  PendingRecoveryCommand
} from './workspace-command';
import { Badge } from '@/shared/ui/shadcn/badge';
import { Button } from '@/shared/ui/shadcn/button';
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle
} from '@/shared/ui/shadcn/card';

interface RecoveryWorkspaceProps {
  apiOpts: GqlOpts;
  beginWrite: BeginWorkspaceWrite;
  writeBlocked?: boolean;
  pendingCommands: Map<string, PendingRecoveryCommand>;
}

/** Operator controls for owner-issued failed lifecycle operations. */
export function RecoveryWorkspace({
  apiOpts,
  beginWrite,
  writeBlocked = false,
  pendingCommands
}: RecoveryWorkspaceProps) {
  const t = useTranslations('modules');
  const [plans, setPlans] = useState<ModuleOperationRecoveryPlan[]>([]);
  const [loading, setLoading] = useState(true);
  const [readError, setReadError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [busyOperation, setBusyOperation] = useState<string | null>(null);
  const busyRef = useRef(false);
  const generation = useRef(0);
  const scopeGeneration = useRef(0);
  // A stale rendered row cannot authorize a recovery command after a new
  // owner read starts or fails.
  const observedPlans = useRef<ModuleOperationRecoveryPlan[] | null>(null);

  const refresh = useCallback(async () => {
    const current = ++generation.current;
    observedPlans.current = null;
    setLoading(true);
    setReadError(null);
    try {
      const next = await listFailedModuleOperationRecoveryPlans(
        undefined,
        10,
        apiOpts
      );
      if (
        !Array.isArray(next) ||
        next.some(
          (plan) =>
            !plan ||
            typeof plan.operationId !== 'string' ||
            !plan.operationId ||
            typeof plan.moduleSlug !== 'string' ||
            !plan.moduleSlug ||
            typeof plan.tenantId !== 'string' ||
            !plan.tenantId ||
            (apiOpts.tenantId && plan.tenantId !== apiOpts.tenantId) ||
            typeof plan.retryable !== 'boolean'
        ) ||
        new Set(next.map((plan) => plan.operationId)).size !== next.length
      ) {
        throw new Error('Recovery plans did not match the current tenant');
      }
      if (current === generation.current) {
        observedPlans.current = next;
        setPlans(next);
      }
    } catch (cause) {
      if (current === generation.current) {
        setPlans([]);
        observedPlans.current = null;
        setReadError(
          cause instanceof Error ? cause.message : t('recovery.load.error')
        );
      }
    } finally {
      if (current === generation.current) setLoading(false);
    }
  }, [apiOpts, t]);

  useLayoutEffect(() => {
    busyRef.current = false;
    setBusyOperation(null);
    setPlans([]);
    setLoading(true);
    setReadError(null);
    setActionError(null);
    observedPlans.current = null;
    return () => {
      generation.current += 1;
      scopeGeneration.current += 1;
      observedPlans.current = null;
    };
  }, [apiOpts]);

  useEffect(() => {
    void refresh();
    return () => {
      generation.current += 1;
    };
  }, [refresh]);

  const execute = async (
    plan: ModuleOperationRecoveryPlan,
    action: 'retry' | 'compensate'
  ) => {
    if (
      busyRef.current ||
      writeBlocked ||
      !observedPlans.current?.includes(plan) ||
      !plan.retryable ||
      (action === 'compensate' && plan.issue !== 'post_hook_failed')
    )
      return;
    const lease = beginWrite();
    if (!lease) return;
    busyRef.current = true;
    setBusyOperation(plan.operationId);
    setActionError(null);
    const commandId = JSON.stringify([
      plan.tenantId,
      plan.operationId,
      plan.moduleSlug,
      action
    ]);
    const scope = scopeGeneration.current;
    let dispatched = false;
    try {
      let command = pendingCommands.get(commandId);
      if (!command) {
        const modules = await listTenantModules(apiOpts);
        if (scope !== scopeGeneration.current) return;
        const current = modules.find(
          (item) => item.moduleSlug === plan.moduleSlug
        );
        if (
          !current ||
          !Number.isSafeInteger(current.revision) ||
          current.revision < 0
        )
          throw new Error(t('recovery.revision.error'));
        command = { revision: current.revision, key: crypto.randomUUID() };
        pendingCommands.set(commandId, command);
      }
      dispatched = true;
      if (action === 'retry') {
        const receipt = await retryFailedModuleOperationPostHook(
          plan.operationId,
          command.revision,
          command.key,
          apiOpts
        );
        if (
          receipt?.operationId !== plan.operationId ||
          receipt.moduleSlug !== plan.moduleSlug ||
          receipt.tenantId !== plan.tenantId ||
          typeof receipt.status !== 'string' ||
          typeof receipt.retryable !== 'boolean'
        )
          throw new Error('Recovery receipt did not match the command');
      } else {
        const receipt = await compensateFailedModuleOperation(
          plan.operationId,
          command.revision,
          command.key,
          apiOpts
        );
        if (
          receipt?.moduleSlug !== plan.moduleSlug ||
          typeof receipt.enabled !== 'boolean' ||
          typeof receipt.settings !== 'string' ||
          !Number.isSafeInteger(receipt.revision) ||
          receipt.revision < command.revision
        )
          throw new Error('Compensation receipt did not match the command');
        parseSettingsObject(receipt.settings);
        lease.acknowledge(receipt.moduleSlug, receipt.revision);
      }
      // A valid receipt settles the exact command, even if the tab unmounted.
      // The shared map is owned by the original workspace, not this child.
      if (pendingCommands.get(commandId) === command)
        pendingCommands.delete(commandId);
      if (scope !== scopeGeneration.current) return;
      toast.success(`${t('recovery.action.success')} ${plan.moduleSlug}`);
    } catch (cause) {
      if (scope !== scopeGeneration.current) return;
      const detail =
        cause instanceof Error ? cause.message : t('recovery.action.error');
      const message = dispatched
        ? `${t('recovery.action.error')}${cause instanceof Error ? `: ${detail}` : ''}`
        : detail;
      setActionError(message);
      toast.error(message);
    } finally {
      try {
        // A failed or lost reply must also reread the owner; never clear the
        // pending key until an exact, valid command receipt is received.
        if (scope === scopeGeneration.current) await refresh();
      } finally {
        await lease.finish();
        if (scope === scopeGeneration.current) {
          busyRef.current = false;
          setBusyOperation(null);
        }
      }
    }
  };

  return (
    <Card>
      <CardHeader>
        <div className='flex flex-wrap items-center justify-between gap-3'>
          <div>
            <CardTitle className='text-base'>{t('recovery.title')}</CardTitle>
            <CardDescription>{t('recovery.description')}</CardDescription>
          </div>
          <Button
            variant='outline'
            size='sm'
            disabled={loading || Boolean(busyOperation)}
            onClick={() => {
              if (!busyRef.current) void refresh();
            }}
          >
            {loading ? t('recovery.refreshing') : t('recovery.refresh')}
          </Button>
        </div>
      </CardHeader>
      <CardContent className='space-y-3'>
        {actionError && (
          <p className='text-destructive text-sm' role='alert'>
            {actionError}
          </p>
        )}
        {readError && (
          <p className='text-destructive text-sm' role='alert'>
            {readError}
          </p>
        )}
        {!loading && !readError && plans.length === 0 && (
          <p className='text-muted-foreground text-sm'>{t('recovery.empty')}</p>
        )}
        {plans.map((plan) => (
          <div
            key={plan.operationId}
            className='flex flex-wrap items-start justify-between gap-3 rounded-md border p-3'
          >
            <div className='space-y-1'>
              <p className='text-sm font-medium'>
                {plan.moduleSlug} /{' '}
                {plan.requestedEnabled
                  ? t('recovery.enable')
                  : t('recovery.disable')}
              </p>
              <p className='text-muted-foreground text-xs'>
                {plan.errorMessage || plan.issue}
              </p>
              {!plan.retryable && (
                <p className='text-muted-foreground text-xs'>
                  {t('recovery.unavailable')}
                </p>
              )}
              <div className='flex flex-wrap gap-2'>
                <Badge variant='outline'>{plan.status}</Badge>
                <Badge variant='outline'>{plan.recommendedAction}</Badge>
                {plan.correlationId && (
                  <Badge variant='secondary'>corr {plan.correlationId}</Badge>
                )}
              </div>
            </div>
            <div className='flex gap-2'>
              <Button
                variant='outline'
                size='sm'
                disabled={
                  writeBlocked ||
                  loading ||
                  Boolean(readError) ||
                  Boolean(busyOperation) ||
                  !plan.retryable
                }
                onClick={() => void execute(plan, 'retry')}
              >
                {t('recovery.retry')}
              </Button>
              <Button
                size='sm'
                disabled={
                  writeBlocked ||
                  loading ||
                  Boolean(readError) ||
                  Boolean(busyOperation) ||
                  !plan.retryable ||
                  plan.issue !== 'post_hook_failed'
                }
                onClick={() => void execute(plan, 'compensate')}
              >
                {t('recovery.compensate')}
              </Button>
            </div>
          </div>
        ))}
      </CardContent>
    </Card>
  );
}
