'use client';

import { useState } from 'react';
import { useTranslations } from '@rustok/next-fluent/client';
import {
  IconAlertTriangle,
  IconCheck,
  IconChevronDown,
  IconChevronRight,
  IconShieldLock
} from '@tabler/icons-react';

import { Badge } from '@/shared/ui/shadcn/badge';
import { Button } from '@/shared/ui/shadcn/button';
import { Input } from '@/shared/ui/shadcn/input';
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle
} from '@/shared/ui/shadcn/card';
import {
  type ModuleTransitionCheckpoint,
  type RetentionHold
} from '@/shared/api/modules';

function shortDigest(digest?: string | null): string {
  if (!digest) return 'None (Initial Install)';
  if (digest.length > 19) {
    return `${digest.slice(0, 10)}...${digest.slice(-6)}`;
  }
  return digest;
}

export type TransitionAction =
  { kind: 'finalize' } | { kind: 'rollback'; reason: string };

interface TransitionControlCardProps {
  checkpoint: ModuleTransitionCheckpoint;
  retentionHolds?: RetentionHold[];
  busy: boolean;
  onAction: (
    checkpoint: ModuleTransitionCheckpoint,
    action: TransitionAction
  ) => void;
}

export function TransitionControlCard({
  checkpoint,
  retentionHolds,
  busy: isBusy,
  onAction
}: TransitionControlCardProps) {
  const t = useTranslations('modules');
  const [showHolds, setShowHolds] = useState(false);
  const [finalizeReview, setFinalizeReview] = useState<string | null>(null);
  const [rollbackReview, setRollbackReview] = useState<string | null>(null);
  const reviewIdentity = JSON.stringify([
    checkpoint.operationId,
    checkpoint.revision,
    checkpoint.state,
    checkpoint.candidateDigest,
    checkpoint.predecessorDigest,
    checkpoint.securityEpoch
  ]);
  const showFinalize = finalizeReview === reviewIdentity;
  const showRollback = rollbackReview === reviewIdentity;
  const [rollbackReason, setRollbackReason] = useState('');

  const isObserving = checkpoint.state === 'OBSERVING';
  const isInterventionRequired = checkpoint.state === 'INTERVENTION_REQUIRED';
  const isConverged = checkpoint.state === 'CONVERGED';
  const recoveryLimitReached = checkpoint.recoveryAttemptCount >= 1;
  const isPastPointOfNoReturn = checkpoint.state === 'POINT_OF_NO_RETURN';
  const revisionKnown =
    Number.isSafeInteger(checkpoint.revision) && checkpoint.revision > 0;
  const canRollback =
    revisionKnown &&
    (isObserving || isInterventionRequired) &&
    Boolean(checkpoint.predecessorDigest) &&
    !recoveryLimitReached;

  const stateBadgeVariant = (() => {
    switch (checkpoint.state) {
      case 'OBSERVING':
        return 'outline';
      case 'CONVERGED':
        return 'default';
      case 'RECOVERED_TO_PREDECESSOR':
        return 'secondary';
      case 'INTERVENTION_REQUIRED':
        return 'destructive';
      default:
        return 'outline';
    }
  })();

  const handleFinalizeTransition = () => {
    if (
      !isBusy &&
      revisionKnown &&
      (isObserving || isPastPointOfNoReturn) &&
      showFinalize
    ) {
      setFinalizeReview(null);
      onAction(checkpoint, { kind: 'finalize' });
    }
  };
  const handleRollback = () => {
    const reason = rollbackReason.trim();
    if (!isBusy && canRollback && showRollback && reason)
      onAction(checkpoint, { kind: 'rollback', reason });
  };

  return (
    <Card className='border-primary/20 bg-card shadow-sm'>
      <CardHeader className='pb-3'>
        <div className='flex flex-wrap items-center justify-between gap-3'>
          <div className='space-y-1'>
            <div className='flex items-center gap-2'>
              <CardTitle className='text-base font-semibold'>
                Module Transition: {checkpoint.moduleSlug}
              </CardTitle>
              <Badge variant={stateBadgeVariant}>
                {checkpoint.state.replace(/_/g, ' ')}
              </Badge>
            </div>
            <CardDescription className='text-xs'>
              Operation ID:{' '}
              <span className='text-foreground font-mono font-medium'>
                {checkpoint.operationId}
              </span>
            </CardDescription>
          </div>

          <div className='flex items-center gap-2'>
            <Badge variant='outline' className='text-xs'>
              Epoch #{checkpoint.securityEpoch}
            </Badge>
            <Badge variant='secondary' className='text-xs'>
              Recovery Attempts: {checkpoint.recoveryAttemptCount} / 1
            </Badge>
          </div>
        </div>
      </CardHeader>

      <CardContent className='space-y-4'>
        {/* Predecessor vs Candidate digests */}
        <div className='grid grid-cols-1 gap-3 text-xs sm:grid-cols-2'>
          <div className='bg-background/50 space-y-1 rounded-md border p-2.5'>
            <span className='text-muted-foreground font-medium'>
              Direct Predecessor (Standby N):
            </span>
            <div className='text-foreground font-mono break-all'>
              {shortDigest(checkpoint.predecessorDigest)}
            </div>
          </div>

          <div className='bg-background/50 space-y-1 rounded-md border p-2.5'>
            <span className='text-muted-foreground font-medium'>
              Candidate Artifact (N+1):
            </span>
            <div className='text-foreground font-mono break-all'>
              {shortDigest(checkpoint.candidateDigest)}
            </div>
          </div>
        </div>

        {/* State Details Note */}
        {checkpoint.stateDetails && (
          <div className='rounded-md border border-blue-500/20 bg-blue-500/10 p-3 text-xs text-blue-600 dark:text-blue-400'>
            <span className='font-semibold'>Transition Detail: </span>
            {checkpoint.stateDetails}
          </div>
        )}

        {/* Anti-Flapping Warning */}
        {recoveryLimitReached && !isConverged && (
          <div className='flex items-start gap-2 rounded-md border border-amber-500/20 bg-amber-500/10 p-3 text-xs text-amber-600 dark:text-amber-400'>
            <IconAlertTriangle className='mt-0.5 h-4 w-4 shrink-0' />
            <div>
              <span className='font-semibold'>Zero-Flapping Invariant: </span>
              Single automatic recovery attempt already executed. Automated
              bouncing is disabled to protect persistent state.
            </div>
          </div>
        )}

        {/* Intervention Required Notice */}
        {isInterventionRequired && (
          <div className='border-destructive/30 bg-destructive/10 text-destructive flex items-start gap-2 rounded-md border p-3 text-xs'>
            <IconShieldLock className='mt-0.5 h-4 w-4 shrink-0' />
            <div>
              <span className='font-semibold'>Intervention Required: </span>
              Automatic transition action stopped, but serving selection was not
              changed. Explicitly roll back or deactivate the candidate if
              traffic must move.
            </div>
          </div>
        )}

        {/* Retention Holds Section */}
        <div className='border-t pt-3'>
          <button
            type='button'
            className='text-muted-foreground hover:text-foreground inline-flex items-center gap-1.5 text-xs font-medium'
            onClick={() => setShowHolds((prev) => !prev)}
          >
            {showHolds ? (
              <IconChevronDown className='h-3.5 w-3.5' />
            ) : (
              <IconChevronRight className='h-3.5 w-3.5' />
            )}
            <span>
              {t('holds.tenant.title')} (
              {retentionHolds?.length ?? t('governance.unavailable')})
            </span>
          </button>

          {showHolds && (
            <div className='bg-background/50 mt-2.5 rounded-md border p-3 text-xs'>
              {!retentionHolds ? (
                <p className='text-muted-foreground'>
                  {t('holds.unavailable')}
                </p>
              ) : retentionHolds.length === 0 ? (
                <p className='text-muted-foreground'>{t('holds.empty')}</p>
              ) : (
                <div className='space-y-2'>
                  {retentionHolds.map((hold) => (
                    <div
                      key={hold.holdId}
                      className='flex items-center justify-between border-b pb-1 font-mono text-[11px] last:border-b-0'
                    >
                      <span className='text-foreground'>
                        {hold.targetType}: {shortDigest(hold.targetIdentity)}
                      </span>
                      <Badge variant='secondary' className='text-[10px]'>
                        {hold.kind}
                      </Badge>
                    </div>
                  ))}
                </div>
              )}
            </div>
          )}
        </div>

        {/* Transition action */}
        <div className='flex flex-wrap items-center justify-between gap-3 border-t pt-3'>
          <div className='flex items-center gap-2'>
            {revisionKnown && (isObserving || isPastPointOfNoReturn) && (
              <Button
                variant='default'
                size='sm'
                disabled={isBusy}
                onClick={() => {
                  setFinalizeReview(showFinalize ? null : reviewIdentity);
                  setRollbackReview(null);
                }}
                className='bg-emerald-600 text-white hover:bg-emerald-500'
              >
                <IconCheck className='mr-1.5 h-3.5 w-3.5' />
                {t('inventory.finalize_review')}
              </Button>
            )}
            {canRollback && (
              <Button
                variant='destructive'
                size='sm'
                disabled={isBusy}
                onClick={() => {
                  setRollbackReview(showRollback ? null : reviewIdentity);
                  setFinalizeReview(null);
                  setRollbackReason('');
                }}
              >
                {showRollback ? t('rollback.cancel') : t('rollback.action')}
              </Button>
            )}
          </div>

          <p className='text-muted-foreground text-[11px]'>
            {t('rollback.owner.detail')}
          </p>
        </div>
        {showFinalize &&
          revisionKnown &&
          (isObserving || isPastPointOfNoReturn) && (
            <div className='space-y-2 rounded-md border p-3'>
              <p className='text-sm'>{t('inventory.finalize_warning')}</p>
              <p className='font-mono text-xs break-all'>
                r{checkpoint.revision} · {checkpoint.candidateDigest}
              </p>
              <div className='flex gap-2'>
                <Button
                  size='sm'
                  disabled={isBusy}
                  onClick={handleFinalizeTransition}
                >
                  {t('inventory.finalize_confirm')}
                </Button>
                <Button
                  size='sm'
                  variant='outline'
                  disabled={isBusy}
                  onClick={() => setFinalizeReview(null)}
                >
                  {t('inventory.close')}
                </Button>
              </div>
            </div>
          )}
        {showRollback && canRollback && (
          <div className='space-y-2 rounded-md border p-3'>
            <label
              htmlFor={`rollback-reason-${checkpoint.operationId}`}
              className='text-xs font-medium'
            >
              {t('rollback.reason')}
            </label>
            <Input
              id={`rollback-reason-${checkpoint.operationId}`}
              disabled={isBusy}
              value={rollbackReason}
              onChange={(event) => setRollbackReason(event.target.value)}
            />
            <Button
              variant='destructive'
              size='sm'
              disabled={isBusy || !rollbackReason.trim()}
              onClick={() => void handleRollback()}
            >
              {t('rollback.confirm')}
            </Button>
          </div>
        )}
      </CardContent>
    </Card>
  );
}
