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
import { IconShield } from '@tabler/icons-react';

import { Badge } from '@/shared/ui/shadcn/badge';
import { Button } from '@/shared/ui/shadcn/button';
import { Checkbox } from '@/shared/ui/shadcn/checkbox';
import { Input } from '@/shared/ui/shadcn/input';
import { Textarea } from '@/shared/ui/shadcn/textarea';
import {
  approveRegistryPublishRequest,
  fetchRegistryPublishRequestStatus,
  getMarketplaceModule,
  holdRegistryPublishRequest,
  rejectRegistryPublishRequest,
  requestChangesRegistryPublishRequest,
  resumeRegistryPublishRequest,
  transferRegistryOwner,
  validateRegistryPublishRequest,
  yankRegistryRelease,
  unyankRegistryRelease,
  type GqlOpts,
  type MarketplaceModule,
  type RegistryMutationResult,
  type RegistryPublishStatusContract
} from '@/shared/api/modules';
import type { BeginWorkspaceWrite } from '../workspace-command';
import {
  REQUEST_GOVERNANCE_ACTIONS,
  REVISION_FENCED_REQUEST_ACTIONS,
  governanceCommandIdentity,
  governanceConfirmationIdentity,
  governanceDetailEvidence,
  isGovernanceAction,
  requireGovernanceReceipt,
  requireGovernanceStatus,
  type GovernanceCommand
} from './governance-contract';

interface GovernanceFormProps {
  module: MarketplaceModule;
  apiOpts?: GqlOpts;
  beginWrite: BeginWorkspaceWrite;
  writeBlocked: boolean;
  onRefresh: () => void;
}

const EMPTY_API_OPTIONS: GqlOpts = {};

export function GovernanceForm({
  module,
  apiOpts = EMPTY_API_OPTIONS,
  beginWrite,
  writeBlocked,
  onRefresh
}: GovernanceFormProps) {
  const t = useTranslations('modules');
  const [dryRun, setDryRun] = useState(true);
  const [reasonCode, setReasonCode] = useState('');
  const [reason, setReason] = useState('');
  const [newOwnerUserId, setNewOwnerUserId] = useState('');
  const [isSubmitting, setIsSubmitting] = useState(false);
  const [result, setResult] = useState<RegistryMutationResult | null>(null);
  const [confirmAction, setConfirmAction] = useState<string | null>(null);

  const requestId = module.registryLifecycle?.latestRequest?.id ?? null;
  const requestRevision =
    module.registryLifecycle?.latestRequest?.revision ?? 0;
  const activeRelease =
    module.registryLifecycle?.latestRelease?.version ?? null;
  const [statusEvidence, setStatusEvidence] = useState<{
    status: RegistryPublishStatusContract;
    scope: GqlOpts;
  } | null>(null);
  const [statusLoading, setStatusLoading] = useState(Boolean(requestId));
  const [statusError, setStatusError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const statusRequest = useRef(0);
  const currentGeneration = useRef(0);
  const statusObservation = useRef<RegistryPublishStatusContract | null>(null);
  const statusRevisionFloor = useRef(0);
  const submitting = useRef(false);

  useLayoutEffect(() => {
    submitting.current = false;
    setIsSubmitting(false);
    setDryRun(true);
    setReason('');
    setReasonCode('');
    setNewOwnerUserId('');
    setConfirmAction(null);
    setResult(null);
    setActionError(null);
    setStatusEvidence(null);
    setStatusError(null);
    setStatusLoading(Boolean(requestId));
    // A revision floor may not cross the request or authentication scope.
    statusRevisionFloor.current = 0;
    statusObservation.current = null;
    return () => {
      statusRequest.current += 1;
      currentGeneration.current += 1;
      statusObservation.current = null;
    };
  }, [apiOpts, module.slug, requestId, activeRelease]);

  const refreshStatus = useCallback(async () => {
    const generation = currentGeneration.current;
    const request = ++statusRequest.current;
    const current = () =>
      generation === currentGeneration.current &&
      request === statusRequest.current;
    statusObservation.current = null;
    setStatusEvidence(null);
    setStatusError(null);
    setConfirmAction(null);
    if (!requestId) {
      setStatusLoading(false);
      return;
    }
    setStatusLoading(true);
    try {
      if (!Number.isSafeInteger(requestRevision) || requestRevision < 0)
        throw new Error(t('governance.status.mismatch'));
      const status = requireGovernanceStatus(
        await fetchRegistryPublishRequestStatus(requestId, apiOpts),
        requestId,
        module.slug,
        Math.max(requestRevision, statusRevisionFloor.current)
      );
      if (current()) {
        statusRevisionFloor.current = status.revision;
        statusObservation.current = status;
        setStatusEvidence({ status, scope: apiOpts });
      }
    } catch (error) {
      if (current())
        setStatusError(
          error instanceof Error ? error.message : t('governance.status.error')
        );
    } finally {
      if (current()) setStatusLoading(false);
    }
  }, [apiOpts, module.slug, requestId, requestRevision, t]);

  useEffect(() => {
    void refreshStatus();
    return () => {
      statusRequest.current += 1;
      statusObservation.current = null;
    };
  }, [refreshStatus]);

  const status =
    statusEvidence?.scope === apiOpts &&
    statusEvidence.status.request_id === requestId &&
    statusEvidence.status.slug === module.slug &&
    statusEvidence.status.revision >= requestRevision
      ? statusEvidence.status
      : null;
  const actionFor = (action: string) => {
    const policy = REQUEST_GOVERNANCE_ACTIONS.has(action)
      ? status?.governanceActions.find((item) => item.key === action)
      : module.registryLifecycle?.governanceActions.find(
          (item) => item.key === action
        );
    return isGovernanceAction(policy) &&
      (REQUEST_GOVERNANCE_ACTIONS.has(action) ||
        governanceDetailEvidence(module, action) !== null)
      ? policy
      : undefined;
  };
  const commandFor = (action: string): GovernanceCommand => ({
    action,
    expectedGovernanceRevision:
      action === 'owner_transfer'
        ? module.registryLifecycle?.ownerBinding?.revision
        : !REQUEST_GOVERNANCE_ACTIONS.has(action)
          ? module.registryLifecycle?.latestRelease?.revision
          : undefined,
    expectedRequestRevision: REVISION_FENCED_REQUEST_ACTIONS.has(action)
      ? status?.revision
      : undefined,
    retryRejected: action === 'validate' && status?.status === 'rejected',
    expectedPublisherId:
      action === 'approve'
        ? (status?.approvalPublisherId ?? undefined)
        : undefined,
    slug: module.slug,
    requestId: REQUEST_GOVERNANCE_ACTIONS.has(action) ? requestId : null,
    version: REQUEST_GOVERNANCE_ACTIONS.has(action)
      ? (status?.version ?? '')
      : action === 'owner_transfer'
        ? ''
        : (activeRelease ?? ''),
    dryRun,
    reason:
      action === 'approve' && !status?.approvalOverrideRequired
        ? ''
        : reason.trim(),
    reasonCode:
      action === 'approve' && !status?.approvalOverrideRequired
        ? ''
        : reasonCode.trim(),
    newOwnerUserId: newOwnerUserId.trim().toLowerCase()
  });
  const signatureFor = (action: string) => {
    const policy = actionFor(action);
    return policy
      ? governanceConfirmationIdentity(
          commandFor(action),
          REQUEST_GOVERNANCE_ACTIONS.has(action)
            ? (status?.revision ?? null)
            : governanceDetailEvidence(module, action),
          policy
        )
      : null;
  };

  const handleAction = async (action: string) => {
    const policy = actionFor(action);
    const requestAction = REQUEST_GOVERNANCE_ACTIONS.has(action);
    if (
      submitting.current ||
      writeBlocked ||
      !policy ||
      (requestAction &&
        (!requestId || !status || statusObservation.current !== status))
    )
      return;
    const cleanReason = reason.trim();
    const cleanCode = reasonCode.trim();
    if (policy.reasonRequired && !cleanReason) {
      toast.error(t('governance.reason.required'));
      return;
    }
    if (policy.reasonCodeRequired && !cleanCode) {
      toast.error(t('governance.reason.code.required'));
      return;
    }
    if (
      cleanCode &&
      policy.reasonCodes.length > 0 &&
      !policy.reasonCodes.includes(cleanCode)
    ) {
      toast.error(
        `${t('governance.reason.code.options')} ${policy.reasonCodes.join(', ')}`
      );
      return;
    }
    if (
      action === 'owner_transfer' &&
      (!/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(
        newOwnerUserId.trim()
      ) ||
        newOwnerUserId.trim() === '00000000-0000-0000-0000-000000000000')
    ) {
      toast.error(t('governance.owner.required'));
      return;
    }
    if ((action === 'yank' || action === 'unyank') && !activeRelease) {
      toast.error(t('governance.release.unavailable'));
      return;
    }
    const command = commandFor(action);
    const signature = signatureFor(action);
    if (!signature) return;
    if (!dryRun && policy.destructive && confirmAction !== signature) {
      setConfirmAction(signature);
      return;
    }
    const lease = beginWrite();
    if (!lease) return;
    const generation = currentGeneration.current;
    const current = () => generation === currentGeneration.current;
    submitting.current = true;
    setConfirmAction(null);
    setIsSubmitting(true);
    setResult(null);
    setActionError(null);
    // Invalidate publication of status reads already in flight.
    statusRequest.current += 1;
    statusObservation.current = null;
    const identity = governanceCommandIdentity(command);
    let dispatched = false;
    try {
      // Review evidence must still match immediately before a live dispatch.
      // Review decisions forward the displayed revision to the owner CAS.
      // Other actions still use this visibility check.
      if (requestAction && status && requestId) {
        const fresh = requireGovernanceStatus(
          await fetchRegistryPublishRequestStatus(requestId, apiOpts),
          requestId,
          module.slug,
          Math.max(status.revision, requestRevision)
        );
        if (!current()) return;
        statusRevisionFloor.current = fresh.revision;
        const freshPolicy = fresh.governanceActions.find(
          (item) => item.key === action
        );
        if (
          !freshPolicy ||
          fresh.version !== command.version ||
          (action === 'approve' &&
            fresh.approvalPublisherId !== command.expectedPublisherId) ||
          governanceConfirmationIdentity(
            command,
            fresh.revision,
            freshPolicy
          ) !== signature
        ) {
          throw new Error(
            'Registry request changed; review the refreshed status before proceeding'
          );
        }
      } else {
        const fresh = await getMarketplaceModule(module.slug, apiOpts);
        if (!current()) return;
        const freshPolicy = fresh?.registryLifecycle?.governanceActions.find(
          (item) => item.key === action
        );
        if (
          !fresh ||
          fresh.slug !== module.slug ||
          !freshPolicy ||
          !isGovernanceAction(freshPolicy) ||
          (action !== 'owner_transfer' &&
            fresh.registryLifecycle?.latestRelease?.version !==
              command.version) ||
          governanceConfirmationIdentity(
            command,
            governanceDetailEvidence(fresh, action),
            freshPolicy
          ) !== signature
        ) {
          throw new Error(
            'Registry release or governance policy changed; review the refreshed catalog'
          );
        }
      }
      const key = lease.keyFor(identity);
      dispatched = true;
      let res: RegistryMutationResult;
      switch (action) {
        case 'validate':
          res = await validateRegistryPublishRequest(
            requestId!,
            command.expectedRequestRevision!,
            command.retryRejected === true,
            dryRun,
            apiOpts,
            key
          );
          break;
        case 'approve':
          res = await approveRegistryPublishRequest(
            requestId!,
            command.expectedRequestRevision!,
            command.expectedPublisherId!,
            command.reason || undefined,
            command.reasonCode || undefined,
            dryRun,
            apiOpts,
            key
          );
          break;
        case 'reject':
          res = await rejectRegistryPublishRequest(
            requestId!,
            command.expectedRequestRevision!,
            cleanReason,
            cleanCode,
            dryRun,
            apiOpts,
            key
          );
          break;
        case 'request_changes':
          res = await requestChangesRegistryPublishRequest(
            requestId!,
            command.expectedRequestRevision!,
            cleanReason,
            cleanCode,
            dryRun,
            apiOpts,
            key
          );
          break;
        case 'hold':
          res = await holdRegistryPublishRequest(
            requestId!,
            command.expectedRequestRevision!,
            cleanReason,
            cleanCode,
            dryRun,
            apiOpts,
            key
          );
          break;
        case 'resume':
          res = await resumeRegistryPublishRequest(
            requestId!,
            command.expectedRequestRevision!,
            cleanReason,
            cleanCode,
            dryRun,
            apiOpts,
            key
          );
          break;
        case 'owner_transfer':
          res = await transferRegistryOwner(
            module.slug,
            command.expectedGovernanceRevision!,
            command.newOwnerUserId,
            cleanReason,
            cleanCode,
            dryRun,
            apiOpts,
            key
          );
          break;
        case 'yank':
          res = await yankRegistryRelease(
            module.slug,
            command.expectedGovernanceRevision!,
            activeRelease!,
            cleanReason,
            cleanCode,
            dryRun,
            apiOpts,
            key
          );
          break;
        case 'unyank':
          res = await unyankRegistryRelease(
            module.slug,
            command.expectedGovernanceRevision!,
            activeRelease!,
            cleanReason,
            cleanCode,
            dryRun,
            apiOpts,
            key
          );
          break;
        default:
          throw new Error(`Unknown governance action: ${action}`);
      }
      requireGovernanceReceipt(res, command);
      lease.confirmKey(identity);
      if (!current()) return;
      setResult(res);
      if (res.accepted) {
        toast.success(
          `${dryRun ? '[Dry-run] ' : ''}Action "${action}" accepted by the registry`
        );
      } else {
        toast.warning(
          `${dryRun ? '[Dry-run] ' : ''}Action returned a non-accepted registry status`
        );
      }
    } catch (error) {
      if (!current()) return;
      const detail =
        error instanceof Error ? error.message : 'Registry request failed';
      const message = dispatched
        ? `Governance outcome not confirmed: ${detail}`
        : detail;
      setActionError(message);
      toast.error(message);
    } finally {
      try {
        if (current()) await refreshStatus();
      } finally {
        await lease.finish();
        if (current()) {
          submitting.current = false;
          setIsSubmitting(false);
        }
      }
    }
  };

  return (
    <div className='bg-background/80 space-y-4 rounded-lg border p-4'>
      <div className='flex flex-wrap items-center justify-between gap-3 border-b pb-3'>
        <div className='flex items-center gap-2'>
          <IconShield className='text-primary h-4 w-4' />
          <h4 className='text-muted-foreground text-xs font-semibold tracking-wider uppercase'>
            Registry Governance & Moderation
          </h4>
        </div>
        <div className='flex items-center space-x-2'>
          <Checkbox
            id='gov-dry-run'
            checked={dryRun}
            disabled={isSubmitting || writeBlocked}
            onCheckedChange={(checked) => setDryRun(Boolean(checked))}
          />
          <label
            htmlFor='gov-dry-run'
            className='cursor-pointer text-xs leading-none font-medium peer-disabled:cursor-not-allowed peer-disabled:opacity-70'
          >
            Dry run preview
          </label>
        </div>
      </div>

      {requestId && (
        <p className='text-muted-foreground text-xs'>
          {t('governance.request')} {requestId}:{' '}
          {statusLoading
            ? t('governance.loading')
            : (status?.status ?? t('governance.unavailable'))}
          {status && ` · revision ${status.revision}`}
          {status?.approvalPublisherId &&
            ` · ${t('governance.reviewed.publisher')} ${status.approvalPublisherId}`}
        </p>
      )}
      {writeBlocked && !isSubmitting && (
        <p role='status' className='text-muted-foreground text-xs'>
          Registry commands are waiting for a confirmed module observation or
          another workspace command.
        </p>
      )}
      {actionError && (
        <p className='text-destructive text-xs' role='alert'>
          {actionError}
        </p>
      )}
      <Button
        variant='outline'
        size='sm'
        disabled={isSubmitting}
        onClick={() => {
          if (submitting.current) return;
          onRefresh();
          void refreshStatus();
        }}
      >
        Refresh registry status
      </Button>
      {statusError && (
        <p className='text-destructive text-xs' role='alert'>
          {statusError}
        </p>
      )}
      {!requestId && (
        <p className='text-muted-foreground text-xs'>
          {t('governance.no.request')}
        </p>
      )}
      {module.registryLifecycle?.ownerBinding && (
        <p className='text-muted-foreground text-xs break-all'>
          Registry owner: {module.registryLifecycle.ownerBinding.owner}
          {module.registryLifecycle.ownerBinding &&
            ` · revision ${module.registryLifecycle.ownerBinding.revision}`}
        </p>
      )}
      {module.registryLifecycle?.latestRelease && (
        <p className='text-muted-foreground text-xs'>
          Release v{activeRelease}:{' '}
          {module.registryLifecycle.latestRelease.status}
          {` · revision ${module.registryLifecycle.latestRelease.revision}`}
        </p>
      )}
      <div className='grid gap-3 sm:grid-cols-2'>
        <div className='space-y-1.5'>
          <label className='text-muted-foreground text-xs font-medium'>
            New Owner User ID (UUID)
          </label>
          <Input
            placeholder='00000000-0000-0000-0000-000000000000'
            value={newOwnerUserId}
            disabled={isSubmitting || writeBlocked}
            onChange={(e) => setNewOwnerUserId(e.target.value)}
            className='text-xs'
          />
        </div>

        <div className='space-y-1.5'>
          <label className='text-muted-foreground text-xs font-medium'>
            Reason Code
          </label>
          <Input
            placeholder='e.g. security_emergency, governance_override, critical_regression'
            value={reasonCode}
            disabled={isSubmitting || writeBlocked}
            onChange={(e) => setReasonCode(e.target.value)}
            className='text-xs'
          />
        </div>

        <div className='space-y-1.5 sm:col-span-2'>
          <label className='text-muted-foreground text-xs font-medium'>
            Detailed Reason / Reviewer Notes
          </label>
          <Textarea
            placeholder='State the explicit rationale for this governance decision...'
            value={reason}
            disabled={isSubmitting || writeBlocked}
            onChange={(e) => setReason(e.target.value)}
            rows={2}
            className='text-xs'
          />
        </div>
      </div>

      <div className='flex flex-wrap items-center gap-2 border-t pt-3'>
        <Button
          variant='outline'
          size='sm'
          disabled={
            isSubmitting ||
            writeBlocked ||
            statusLoading ||
            !actionFor('validate')
          }
          onClick={() => handleAction('validate')}
          className='text-xs'
        >
          {confirmAction === signatureFor('validate') && confirmAction !== null
            ? 'Confirm Validate?'
            : 'Validate'}
        </Button>
        <Button
          variant='default'
          size='sm'
          disabled={
            isSubmitting ||
            writeBlocked ||
            statusLoading ||
            !actionFor('approve')
          }
          onClick={() => handleAction('approve')}
          className='bg-emerald-600 text-xs hover:bg-emerald-500'
        >
          {confirmAction === signatureFor('approve') && confirmAction !== null
            ? 'Confirm Approve?'
            : 'Approve'}
        </Button>
        <Button
          variant='outline'
          size='sm'
          disabled={
            isSubmitting ||
            writeBlocked ||
            statusLoading ||
            !actionFor('request_changes')
          }
          onClick={() => handleAction('request_changes')}
          className='text-xs'
        >
          {confirmAction === signatureFor('request_changes') &&
          confirmAction !== null
            ? 'Confirm Request Changes?'
            : 'Request Changes'}
        </Button>
        <Button
          variant='outline'
          size='sm'
          disabled={
            isSubmitting || writeBlocked || statusLoading || !actionFor('hold')
          }
          onClick={() => handleAction('hold')}
          className='text-xs'
        >
          {confirmAction === signatureFor('hold') && confirmAction !== null
            ? 'Confirm Hold?'
            : 'Hold'}
        </Button>
        <Button
          variant='outline'
          size='sm'
          disabled={
            isSubmitting ||
            writeBlocked ||
            statusLoading ||
            !actionFor('resume')
          }
          onClick={() => handleAction('resume')}
          className='text-xs'
        >
          {confirmAction === signatureFor('resume') && confirmAction !== null
            ? 'Confirm Resume?'
            : 'Resume'}
        </Button>
        <Button
          variant='destructive'
          size='sm'
          disabled={
            isSubmitting ||
            writeBlocked ||
            statusLoading ||
            !actionFor('reject')
          }
          onClick={() => handleAction('reject')}
          className='text-xs'
        >
          {confirmAction !== null && confirmAction === signatureFor('reject')
            ? 'Confirm Reject?'
            : 'Reject'}
        </Button>
        <Button
          variant='outline'
          size='sm'
          disabled={
            isSubmitting || writeBlocked || !actionFor('owner_transfer')
          }
          onClick={() => handleAction('owner_transfer')}
          className='text-xs'
        >
          {confirmAction !== null &&
          confirmAction === signatureFor('owner_transfer')
            ? 'Confirm Transfer?'
            : 'Transfer Owner'}
        </Button>
        <Button
          variant='destructive'
          size='sm'
          disabled={isSubmitting || writeBlocked || !actionFor('yank')}
          onClick={() => handleAction('yank')}
          className='text-xs'
        >
          {confirmAction !== null && confirmAction === signatureFor('yank')
            ? 'Confirm Yank?'
            : `Yank v${activeRelease}`}
        </Button>
        <Button
          variant='outline'
          size='sm'
          disabled={isSubmitting || writeBlocked || !actionFor('unyank')}
          onClick={() => handleAction('unyank')}
          className='text-xs'
        >
          {confirmAction !== null && confirmAction === signatureFor('unyank')
            ? 'Confirm Unyank?'
            : `Unyank v${activeRelease}`}
        </Button>
      </div>

      {result && (
        <div className='bg-background mt-3 space-y-2 rounded-md border p-3 text-xs'>
          <div className='flex items-center justify-between'>
            <span className='text-foreground font-semibold'>
              Action: {result.action} {result.dry_run ? '(dry-run)' : ''}
            </span>
            <Badge variant={result.accepted ? 'default' : 'destructive'}>
              {result.accepted ? 'Accepted' : 'Pending / Rejected'}
            </Badge>
          </div>
          {result.resultingRequestRevision != null && (
            <p className='text-muted-foreground'>
              {result.status} · r{result.resultingRequestRevision}
            </p>
          )}
          {result.next_step && (
            <p className='text-muted-foreground'>
              <span className='text-foreground font-medium'>Next step: </span>
              {result.next_step}
            </p>
          )}
          {result.warnings.length > 0 && (
            <div className='text-amber-600 dark:text-amber-400'>
              <p className='font-medium'>Warnings:</p>
              <ul className='list-disc space-y-0.5 pl-4'>
                {result.warnings.map((w, idx) => (
                  <li key={idx}>{w}</li>
                ))}
              </ul>
            </div>
          )}
          {result.errors.length > 0 && (
            <div className='text-destructive'>
              <p className='font-medium'>Errors:</p>
              <ul className='list-disc space-y-0.5 pl-4'>
                {result.errors.map((e, idx) => (
                  <li key={idx}>{e}</li>
                ))}
              </ul>
            </div>
          )}
        </div>
      )}
    </div>
  );
}
