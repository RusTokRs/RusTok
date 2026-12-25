'use client';

import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState
} from 'react';
import { useTranslations } from '@rustok/next-fluent/client';
import {
  listTenantArtifactInstallations,
  executeArtifactInventoryCommand,
  type ArtifactInstallationInventoryItem,
  type ArtifactInventoryAction,
  type ArtifactInventoryCommand,
  type ArtifactInventoryReceipt,
  type GqlOpts
} from '@/shared/api/modules';
import { Button } from '@/shared/ui/shadcn/button';
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle
} from '@/shared/ui/shadcn/card';
import { Input } from '@/shared/ui/shadcn/input';
import { Label } from '@/shared/ui/shadcn/label';
import {
  inventoryActions,
  inventoryInputValid,
  freezeInventoryCommand,
  rollbackTarget,
  validArtifactInventory,
  validInventoryReceipt
} from './artifact-inventory-model';

type State =
  | { stage: 'idle' }
  | {
      stage: 'review';
      selected: ArtifactInstallationInventoryItem;
      action: ArtifactInventoryAction;
    }
  | {
      stage: 'confirming';
      command: ArtifactInventoryCommand;
      selected: ArtifactInstallationInventoryItem;
    }
  | {
      stage: 'uncertain';
      command: ArtifactInventoryCommand;
      selected: ArtifactInstallationInventoryItem;
      error: string;
    }
  | {
      stage: 'receipt';
      receipt: ArtifactInventoryReceipt;
      selected: ArtifactInstallationInventoryItem;
    };

const idle: State = { stage: 'idle' };

export function ArtifactInventoryPanel({
  apiOpts,
  writeBlocked,
  beginWrite,
  refreshEpoch
}: {
  apiOpts: GqlOpts;
  writeBlocked: boolean;
  beginWrite: () => (() => Promise<void>) | null;
  refreshEpoch: number;
}) {
  const t = useTranslations('modules');
  const scope = JSON.stringify([
    apiOpts.expectedSessionId,
    apiOpts.tenantId,
    apiOpts.tenantSlug
  ]);
  const scopeRef = useRef({ scope });
  const readGeneration = useRef(0);
  const stateRef = useRef<State>(idle);
  const observed = useRef<ArtifactInstallationInventoryItem[] | null>(null);
  const [inventory, setInventory] = useState<{
    scope: string;
    rows?: ArtifactInstallationInventoryItem[];
    error?: string;
  }>({ scope });
  const [snapshot, setSnapshot] = useState<{ scope: string; state: State }>({
    scope,
    state: idle
  });
  const [reason, setReason] = useState('');
  const [seconds, setSeconds] = useState('300');
  const hasScope = Boolean(
    apiOpts.expectedSessionId && apiOpts.tenantId && apiOpts.tenantSlug
  );
  const rows = inventory.scope === scope ? inventory.rows : undefined;
  const state = snapshot.scope === scope ? snapshot.state : idle;

  useLayoutEffect(() => {
    scopeRef.current = { scope };
    readGeneration.current++;
    observed.current = null;
    stateRef.current = idle;
    setInventory({ scope });
    setSnapshot({ scope, state: idle });
    setReason('');
    setSeconds('300');
    return () => {
      scopeRef.current = { scope: '' };
      readGeneration.current++;
      observed.current = null;
      stateRef.current = idle;
    };
  }, [scope]);

  const refresh = useCallback(async () => {
    if (!hasScope || scopeRef.current.scope !== scope) return;
    const stamp = scopeRef.current;
    const generation = ++readGeneration.current;
    observed.current = null;
    setInventory({ scope });
    try {
      const items = await listTenantArtifactInstallations(apiOpts);
      if (scopeRef.current !== stamp || readGeneration.current !== generation)
        return;
      if (!validArtifactInventory(items))
        throw new Error(t('admission.invalid'));
      observed.current = items;
      setInventory({ scope, rows: items });
    } catch (error) {
      if (scopeRef.current === stamp && readGeneration.current === generation)
        setInventory({
          scope,
          error: error instanceof Error ? error.message : t('admission.invalid')
        });
    }
  }, [apiOpts, hasScope, scope, t]);

  useEffect(() => {
    void refresh();
  }, [refresh, refreshEpoch]);

  const publish = (next: State) => {
    stateRef.current = next;
    setSnapshot({ scope, state: next });
  };

  const review = (
    selected: ArtifactInstallationInventoryItem,
    action: ArtifactInventoryAction
  ) => {
    if (
      stateRef.current.stage !== 'idle' ||
      !hasScope ||
      writeBlocked ||
      scopeRef.current.scope !== scope ||
      !observed.current?.includes(selected) ||
      !inventoryActions(selected, observed.current ?? []).includes(action)
    )
      return;
    setReason('');
    setSeconds('300');
    publish({ stage: 'review', selected, action });
  };

  const confirm = async () => {
    if (!hasScope || writeBlocked || scopeRef.current.scope !== scope) return;
    const current = stateRef.current;
    if (current.stage !== 'review' && current.stage !== 'uncertain') return;
    const selected = current.selected;
    // A fresh review must still match the latest owner observation. An
    // uncertain receipt retry deliberately ignores mutable inventory.
    if (current.stage === 'review' && !observed.current?.includes(selected))
      return;
    const command =
      current.stage === 'uncertain'
        ? current.command
        : freezeInventoryCommand(
            selected,
            observed.current ?? [],
            current.action,
            reason,
            seconds,
            crypto.randomUUID()
          );
    if (!command) return;
    const finish = beginWrite();
    if (!finish) return;
    const stamp = scopeRef.current;
    publish({ stage: 'confirming', command, selected });
    try {
      const receipt = await executeArtifactInventoryCommand(command, apiOpts);
      if (scopeRef.current !== stamp) return;
      if (!validInventoryReceipt(command, receipt))
        throw new Error(t('admission.invalid'));
      publish({ stage: 'receipt', receipt, selected });
    } catch (error) {
      if (scopeRef.current === stamp)
        publish({
          stage: 'uncertain',
          command,
          selected,
          error: error instanceof Error ? error.message : t('admission.invalid')
        });
    } finally {
      await finish();
      if (scopeRef.current === stamp) void refresh();
    }
  };

  const canConfirm =
    state.stage === 'review' &&
    rows?.includes(state.selected) &&
    inventoryInputValid(
      state.selected,
      rows ?? [],
      state.action,
      reason,
      seconds
    );

  const action =
    state.stage === 'review'
      ? state.action
      : state.stage === 'idle'
        ? undefined
        : state.stage === 'receipt'
          ? state.receipt.action
          : state.command.action;
  const actionLabels: Record<ArtifactInventoryAction, string> = {
    activate: t('inventory.review'),
    enable: t('inventory.enable'),
    disable: t('inventory.disable'),
    deactivate: t('inventory.deactivate'),
    uninstall: t('inventory.uninstall'),
    rollback: t('inventory.rollback')
  };
  const target =
    state.stage === 'review' && state.action === 'rollback'
      ? rollbackTarget(state.selected, rows ?? [])
      : undefined;
  return (
    <Card>
      <CardHeader>
        <CardTitle className='text-base'>{t('inventory.title')}</CardTitle>
        <CardDescription>{t('inventory.description')}</CardDescription>
      </CardHeader>
      <CardContent className='space-y-4'>
        <Button
          variant='outline'
          disabled={!hasScope || state.stage === 'confirming'}
          onClick={() => void refresh()}
        >
          {t('inventory.refresh')}
        </Button>
        {!hasScope ? (
          <p role='status'>{t('admission.scope_unavailable')}</p>
        ) : !rows && (!inventory.error || inventory.scope !== scope) ? (
          <p role='status'>{t('inventory.loading')}</p>
        ) : inventory.scope === scope && inventory.error ? (
          <p role='alert' className='text-destructive'>
            {inventory.error}
          </p>
        ) : rows?.length === 0 ? (
          <p role='status'>{t('inventory.empty')}</p>
        ) : null}
        {rows?.map((item) => (
          <div
            key={item.installationId}
            className='space-y-1 rounded-md border p-3 text-sm break-all'
          >
            <p className='font-semibold'>
              {item.slug} · {item.version}
            </p>
            <p>
              {t(
                item.scopeKind === 'platform'
                  ? 'inventory.platform_scope'
                  : 'inventory.tenant_scope'
              )}
            </p>
            <p>
              {t('inventory.status')}: {item.status} ·{' '}
              {t('admission.registration')}: {item.permissionRegistration}
            </p>
            <p className='font-mono text-xs'>
              {item.installationId} · r{item.revision}
            </p>
            <p className='font-mono text-xs'>
              {t('admission.manifest')}: {item.manifestDigest}
            </p>
            <p className='font-mono text-xs'>
              {t('admission.payload')}: {item.payloadDigest}
            </p>
            {item.tenantIntent && (
              <p>
                {t('inventory.intent')}:{' '}
                {item.tenantIntent.enabled
                  ? t('inventory.enabled')
                  : t('inventory.disabled')}{' '}
                · r{item.tenantIntent.revision}
              </p>
            )}
            <div className='flex flex-wrap gap-2'>
              {inventoryActions(item, rows ?? []).map((operation) => (
                <Button
                  key={operation}
                  size='sm'
                  variant='outline'
                  disabled={writeBlocked || state.stage !== 'idle'}
                  onClick={() => review(item, operation)}
                >
                  {actionLabels[operation]}
                </Button>
              ))}
            </div>
          </div>
        ))}
        {state.stage !== 'idle' && (
          <div className='space-y-3 rounded-md border p-4 text-sm'>
            <p className='font-semibold'>
              {state.selected.slug} · {state.selected.version} · r
              {state.selected.revision}
            </p>
            {action && <p className='font-semibold'>{actionLabels[action]}</p>}
            {(action === 'enable' || action === 'disable') &&
              state.selected.tenantIntent && (
                <p>
                  {t('inventory.intent_revision')}: r
                  {state.selected.tenantIntent.expectedRevision}
                </p>
              )}
            {target && (
              <p className='break-all'>
                {t('inventory.rollback_target')}: {target.slug} ·{' '}
                {target.version} · {target.installationId} ·{' '}
                {target.manifestDigest} · {target.payloadDigest} ·{' '}
                {t('inventory.grant_revision')}:{' '}
                {target.capabilityGrantRevision}
              </p>
            )}
            {state.stage === 'review' ? (
              <>
                <Label htmlFor='artifact-activation-reason'>
                  {t('inventory.reason')}
                </Label>
                <Input
                  id='artifact-activation-reason'
                  value={reason}
                  maxLength={512}
                  onChange={(event) => setReason(event.target.value)}
                />
                {state.action === 'activate' && (
                  <>
                    <Label htmlFor='artifact-activation-seconds'>
                      {t('inventory.seconds')}
                    </Label>
                    <Input
                      id='artifact-activation-seconds'
                      type='number'
                      min={1}
                      max={604800}
                      value={seconds}
                      onChange={(event) => setSeconds(event.target.value)}
                    />
                  </>
                )}
                {!rows?.includes(state.selected) && (
                  <p role='alert'>{t('inventory.stale')}</p>
                )}
              </>
            ) : null}
            {'command' in state && (
              <p className='font-mono break-all'>
                {t('admission.idempotency')}: {state.command.idempotencyKey}
              </p>
            )}
            {state.stage === 'uncertain' && (
              <p role='alert' className='text-destructive'>
                {t('admission.uncertain')} {state.error}
              </p>
            )}
            {state.stage === 'receipt' && (
              <div role='status'>
                <p>
                  {state.receipt.action === 'activate'
                    ? t('inventory.receipt')
                    : t('inventory.operation_receipt')}
                </p>
                <p className='font-mono break-all'>
                  {'operationId' in state.receipt.receipt
                    ? state.receipt.receipt.operationId
                    : `r${state.receipt.receipt.revision}`}
                </p>
              </div>
            )}
            {state.stage !== 'receipt' && (
              <Button
                disabled={
                  writeBlocked ||
                  state.stage === 'confirming' ||
                  (state.stage === 'review' && !canConfirm)
                }
                onClick={() => void confirm()}
              >
                {state.stage === 'confirming'
                  ? action === 'activate'
                    ? t('inventory.confirming')
                    : t('inventory.operation_confirming')
                  : state.stage === 'uncertain'
                    ? t('admission.retry')
                    : action === 'activate'
                      ? t('inventory.confirm')
                      : t('inventory.operation_confirm')}
              </Button>
            )}
            <Button
              variant='outline'
              disabled={state.stage === 'confirming'}
              onClick={() => {
                if (stateRef.current.stage !== 'confirming') publish(idle);
              }}
            >
              {state.stage === 'uncertain'
                ? t('admission.discard')
                : t('inventory.close')}
            </Button>
          </div>
        )}
        <p className='text-muted-foreground text-xs'>
          {t('inventory.operation_warning')}
        </p>
        <p className='text-muted-foreground text-xs'>
          {t('inventory.not_rollout')}
        </p>
      </CardContent>
    </Card>
  );
}
