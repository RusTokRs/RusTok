'use client';

import { useLayoutEffect, useRef, useState } from 'react';
import { useTranslations } from '@rustok/next-fluent/client';
import {
  confirmArtifactAdmission,
  previewArtifactAdmission,
  type ArtifactAdmissionConfirmation,
  type ArtifactAdmissionPreview,
  type ArtifactAdmissionReceipt,
  type GqlOpts,
  type MarketplaceModule
} from '@/shared/api/modules';
import { Button } from '@/shared/ui/shadcn/button';
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle
} from '@/shared/ui/shadcn/card';
import { Label } from '@/shared/ui/shadcn/label';
import {
  admissionSelectionKey,
  artifactAdmissionChoices,
  reviewedAdmission,
  validAdmissionReceipt
} from './artifact-admission-model';

type Review = {
  preview: ArtifactAdmissionPreview;
  command: ArtifactAdmissionConfirmation;
};
type State =
  | { stage: 'idle' | 'reviewing' }
  | { stage: 'preview-error'; error: string }
  | ({ stage: 'reviewed' | 'confirming' } & Review)
  | ({ stage: 'uncertain'; error: string } & Review)
  | ({ stage: 'receipt'; receipt: ArtifactAdmissionReceipt } & Review);

const idle: State = { stage: 'idle' };

export function ArtifactAdmissionPanel({
  catalog,
  apiOpts,
  writeBlocked,
  beginWrite
}: {
  catalog: MarketplaceModule[];
  apiOpts: GqlOpts;
  writeBlocked: boolean;
  beginWrite: () => (() => Promise<void>) | null;
}) {
  const t = useTranslations('modules');
  const scope = JSON.stringify([
    apiOpts.expectedSessionId,
    apiOpts.tenantId,
    apiOpts.tenantSlug
  ]);
  const lineage = useRef({ scope, generation: 0 });
  const currentState = useRef<State>(idle);
  const [snapshot, setSnapshot] = useState<{ scope: string; state: State }>({
    scope,
    state: idle
  });
  const [selectionKey, setSelectionKey] = useState('');
  const choices = artifactAdmissionChoices(catalog);
  const selection = choices.find(
    (value) => admissionSelectionKey(value) === selectionKey
  );
  const state = snapshot.scope === scope ? snapshot.state : idle;
  const hasScope = Boolean(
    apiOpts.expectedSessionId && apiOpts.tenantId && apiOpts.tenantSlug
  );

  useLayoutEffect(() => {
    lineage.current = { scope, generation: lineage.current.generation + 1 };
    currentState.current = idle;
    setSnapshot({ scope, state: idle });
    setSelectionKey('');
    return () => {
      lineage.current = {
        scope: '',
        generation: lineage.current.generation + 1
      };
      currentState.current = idle;
    };
  }, [scope]);

  const publish = (next: State) => {
    currentState.current = next;
    setSnapshot({ scope, state: next });
  };

  const isCurrent = (stamp: typeof lineage.current) =>
    lineage.current === stamp;

  const review = async () => {
    if (
      !hasScope ||
      writeBlocked ||
      lineage.current.scope !== scope ||
      !selection ||
      !['idle', 'preview-error'].includes(currentState.current.stage)
    )
      return;
    const stamp = lineage.current;
    publish({ stage: 'reviewing' });
    try {
      const preview = await previewArtifactAdmission(selection, apiOpts);
      if (!isCurrent(stamp)) return;
      const command = reviewedAdmission(
        selection,
        preview,
        crypto.randomUUID()
      );
      if (!command) throw new Error(t('admission.invalid'));
      publish({ stage: 'reviewed', preview, command });
    } catch (error) {
      if (isCurrent(stamp))
        publish({
          stage: 'preview-error',
          error: error instanceof Error ? error.message : t('admission.invalid')
        });
    }
  };

  const confirm = async () => {
    const before = currentState.current;
    if (
      !hasScope ||
      writeBlocked ||
      lineage.current.scope !== scope ||
      !(
        before.stage === 'reviewed' ||
        before.stage === 'uncertain' ||
        (before.stage === 'receipt' &&
          before.receipt.permissionRegistration === 'pending')
      )
    )
      return;
    const finish = beginWrite();
    if (!finish) return;
    const stamp = lineage.current;
    const reviewed = { preview: before.preview, command: before.command };
    publish({ stage: 'confirming', ...reviewed });
    try {
      const receipt = await confirmArtifactAdmission(reviewed.command, apiOpts);
      if (!isCurrent(stamp)) return;
      if (!validAdmissionReceipt(receipt))
        throw new Error(t('admission.invalid'));
      publish({ stage: 'receipt', ...reviewed, receipt });
    } catch (error) {
      if (isCurrent(stamp))
        publish({
          stage: 'uncertain',
          ...reviewed,
          error: error instanceof Error ? error.message : t('admission.invalid')
        });
    } finally {
      await finish();
    }
  };

  const busy = state.stage === 'reviewing' || state.stage === 'confirming';
  const canSelect = state.stage === 'idle' || state.stage === 'preview-error';
  const reviewed = 'command' in state ? state : null;
  const pending =
    state.stage === 'receipt' &&
    state.receipt.permissionRegistration === 'pending';

  return (
    <Card>
      <CardHeader>
        <CardTitle className='text-base'>{t('admission.title')}</CardTitle>
        <CardDescription>{t('admission.description')}</CardDescription>
      </CardHeader>
      <CardContent className='space-y-4'>
        {!hasScope && (
          <p role='status' className='text-muted-foreground text-sm'>
            {t('admission.scope_unavailable')}
          </p>
        )}
        {!reviewed && (
          <>
            <div className='space-y-2'>
              <Label htmlFor='artifact-admission-release'>
                {t('admission.release')}
              </Label>
              <select
                id='artifact-admission-release'
                className='border-input bg-background flex w-full rounded-md border px-3 py-2 text-sm'
                value={selection ? selectionKey : ''}
                onChange={(event) => {
                  if (
                    !['idle', 'preview-error'].includes(
                      currentState.current.stage
                    )
                  )
                    return;
                  setSelectionKey(event.target.value);
                  publish(idle);
                }}
                disabled={
                  !hasScope || !canSelect || writeBlocked || !choices.length
                }
              >
                <option value=''>{t('admission.select')}</option>
                {choices.map((candidate) => (
                  <option
                    key={admissionSelectionKey(candidate)}
                    value={admissionSelectionKey(candidate)}
                  >
                    {candidate.slug} · {candidate.version}
                  </option>
                ))}
              </select>
            </div>
            {!choices.length && (
              <p role='status' className='text-muted-foreground text-sm'>
                {t('admission.empty')}
              </p>
            )}
            <Button
              disabled={!hasScope || !selection || !canSelect || writeBlocked}
              onClick={() => void review()}
            >
              {state.stage === 'reviewing'
                ? t('admission.reviewing')
                : t('admission.review')}
            </Button>
          </>
        )}
        {state.stage === 'preview-error' && (
          <p role='alert' className='text-destructive text-sm'>
            {state.error}
          </p>
        )}
        {reviewed && (
          <div className='space-y-3 text-sm'>
            <p className='font-semibold'>
              {reviewed.preview.slug} · {reviewed.preview.version}
            </p>
            <dl className='space-y-2 break-all'>
              <div>
                <dt>{t('admission.manifest')}</dt>
                <dd className='font-mono text-xs'>
                  {reviewed.preview.manifestDigest}
                </dd>
              </div>
              <div>
                <dt>{t('admission.payload')}</dt>
                <dd className='font-mono text-xs'>
                  {reviewed.preview.payloadDigest}
                </dd>
              </div>
              <div>
                <dt>{t('admission.confirmation')}</dt>
                <dd className='font-mono text-xs'>
                  {reviewed.command.confirmationDigest}
                </dd>
              </div>
              <div>
                <dt>{t('admission.idempotency')}</dt>
                <dd className='font-mono text-xs'>
                  {reviewed.command.idempotencyKey}
                </dd>
              </div>
              <div>
                <dt>{t('admission.policy')}</dt>
                <dd className='font-mono'>
                  {reviewed.preview.trustPolicyRevision} /{' '}
                  {reviewed.preview.capabilityPolicyRevision} /{' '}
                  {reviewed.preview.capabilityGrantRevision}
                </dd>
              </div>
            </dl>
            <div>
              <p className='font-semibold'>{t('admission.dependencies')}</p>
              {reviewed.preview.dependencies.length ? (
                <ul className='list-disc space-y-2 pl-5'>
                  {reviewed.preview.dependencies.map((node) => (
                    <li key={node.slug}>
                      {node.slug} · {node.version}
                      <div className='font-mono text-xs break-all'>
                        {t('admission.manifest')}: {node.manifestDigest}
                      </div>
                      <div className='font-mono text-xs break-all'>
                        {t('admission.payload')}: {node.payloadDigest}
                      </div>
                    </li>
                  ))}
                </ul>
              ) : (
                <p>{t('admission.none')}</p>
              )}
            </div>
            <div>
              <p className='font-semibold'>{t('admission.grants')}</p>
              {reviewed.preview.grantedCapabilities.length ? (
                <ul className='list-disc pl-5'>
                  {reviewed.preview.grantedCapabilities.map((name, index) => (
                    <li key={`${name}-${index}`}>{name}</li>
                  ))}
                </ul>
              ) : (
                <p>{t('admission.none')}</p>
              )}
            </div>
            {state.stage === 'uncertain' && (
              <p role='alert' className='text-destructive'>
                {t('admission.uncertain')} {state.error}
              </p>
            )}
            {state.stage === 'receipt' && (
              <div role='status' className='space-y-2'>
                <p>
                  {t(
                    state.receipt.created
                      ? 'admission.admitted'
                      : 'admission.replayed'
                  )}
                </p>
                <p className='font-mono break-all'>
                  {state.receipt.installationId}
                </p>
                <p>
                  {t('admission.registration')}:{' '}
                  {state.receipt.permissionRegistration}
                </p>
                {pending && <p>{t('admission.pending')}</p>}
              </div>
            )}
            <div className='flex flex-wrap gap-2'>
              {(state.stage !== 'receipt' || pending) && (
                <Button
                  disabled={!hasScope || busy || writeBlocked}
                  onClick={() => void confirm()}
                >
                  {state.stage === 'confirming'
                    ? t('admission.confirming')
                    : state.stage === 'uncertain' || pending
                      ? t('admission.retry')
                      : t('admission.confirm')}
                </Button>
              )}
              <Button
                variant='outline'
                disabled={busy}
                onClick={() => {
                  if (
                    !['reviewing', 'confirming'].includes(
                      currentState.current.stage
                    )
                  )
                    publish(idle);
                }}
              >
                {state.stage === 'uncertain' || pending
                  ? t('admission.discard')
                  : t('admission.reset')}
              </Button>
            </div>
          </div>
        )}
        <p className='text-muted-foreground text-xs'>
          {t('admission.not_activation')}
        </p>
      </CardContent>
    </Card>
  );
}
