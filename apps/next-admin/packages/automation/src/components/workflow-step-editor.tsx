'use client';
import { useTranslations } from '@rustok/next-fluent/client';

import { Textarea } from '@/shared/ui/shadcn/textarea';
import { Input } from '@/shared/ui/shadcn/input';
import { Button } from '@/shared/ui/shadcn/button';
import { useEffect, useRef, useState } from 'react';
import type { GqlOpts, WorkflowStep, CreateStepInput } from '../api/workflows';
import {
  addWorkflowStep,
  deleteWorkflowStep,
  updateWorkflowStep
} from '../api/workflows';
import {
  STEP_TYPES,
  STEP_EXAMPLES,
  scenarioStepInput,
  stepDraft
} from '../core/scenario-step';

interface WorkflowStepEditorProps {
  workflowId: string;
  steps: WorkflowStep[];
  cron: boolean;
  opts: GqlOpts;
  reload: () => void;
}

export function WorkflowStepEditor({
  workflowId,
  steps,
  cron,
  opts,
  reload
}: WorkflowStepEditorProps) {
  const t = useTranslations('automation');
  const [draft, setDraft] = useState(() => stepDraft(steps));
  const [pending, setPending] = useState(false);
  const inFlight = useRef(false);
  const live = useRef(true);
  useEffect(() => {
    live.current = true;
    return () => {
      live.current = false;
    };
  }, []);
  const [error, setError] = useState<string>();
  const available = STEP_TYPES.filter(
    (kind) => !cron || kind !== 'WAIT_FOR_SIGNAL'
  );

  async function mutate(action: () => Promise<unknown>) {
    if (inFlight.current) return;
    inFlight.current = true;
    setPending(true);
    setError(undefined);
    try {
      await action();
      if (live.current) reload();
    } catch {
      if (live.current) setError(t('stepFailed'));
    } finally {
      inFlight.current = false;
      if (live.current) setPending(false);
    }
  }

  function handleSave() {
    const result = scenarioStepInput(draft, steps, cron);
    if (!result.ok) {
      setError(t(result.error));
      return;
    }
    void mutate(() =>
      draft.id
        ? updateWorkflowStep(workflowId, draft.id, result.input, opts)
        : addWorkflowStep(workflowId, result.input, opts)
    );
  }

  return (
    <section className='space-y-4'>
      <h2 className='text-lg font-semibold'>{t('steps')}</h2>
      {steps.length === 0 ? (
        <p className='text-muted-foreground text-sm'>{t('emptySteps')}</p>
      ) : (
        <ol className='space-y-2'>
          {[...steps]
            .sort((a, b) => a.position - b.position || a.id.localeCompare(b.id))
            .map((step) => (
              <li
                key={step.id}
                className='flex flex-wrap items-center gap-3 rounded border px-4 py-3 text-sm'
              >
                <span className='font-mono'>
                  {step.position} · {step.stepType}
                </span>
                <span className='text-muted-foreground text-xs'>
                  {step.onError} · {step.timeoutMs ?? '—'} ms
                </span>
                <Button
                  disabled={pending}
                  variant='outline'
                  onClick={() => {
                    setDraft(stepDraft(steps, step));
                    setError(undefined);
                  }}
                >
                  {t('editStep')}
                </Button>
                <Button
                  disabled={pending}
                  variant='outline'
                  onClick={() =>
                    void mutate(() =>
                      deleteWorkflowStep(workflowId, step.id, opts)
                    )
                  }
                >
                  {t('remove')}
                </Button>
              </li>
            ))}
        </ol>
      )}
      <fieldset disabled={pending} className='space-y-3 rounded border p-4'>
        <legend>{draft.id ? t('editStep') : t('append')}</legend>
        <div className='grid gap-3 sm:grid-cols-2'>
          <label>
            {t('type')}
            <select
              className='block w-full rounded border p-2'
              value={draft.stepType}
              onChange={(e) => {
                const kind = e.target.value as (typeof STEP_TYPES)[number];
                setDraft((p) => ({
                  ...p,
                  stepType: kind,
                  config: JSON.stringify(STEP_EXAMPLES[kind], null, 2),
                  onError: kind === 'WAIT_FOR_SIGNAL' ? 'STOP' : p.onError
                }));
              }}
            >
              {!available.some((kind) => kind === draft.stepType) && (
                <option value={draft.stepType} disabled>
                  {draft.stepType}
                </option>
              )}
              {available.map((kind) => (
                <option key={kind}>{kind}</option>
              ))}
            </select>
          </label>
          <label>
            {t('policy')}
            <select
              className='block w-full rounded border p-2'
              value={draft.onError}
              onChange={(e) =>
                setDraft((p) => ({
                  ...p,
                  onError: e.target.value as CreateStepInput['onError']
                }))
              }
            >
              <option value='STOP'>STOP</option>
              {draft.stepType !== 'WAIT_FOR_SIGNAL' && (
                <>
                  <option value='SKIP'>SKIP</option>
                  <option value='RETRY'>RETRY</option>
                </>
              )}
            </select>
          </label>
          <label>
            {t('position')}
            <Input
              type='number'
              value={draft.position}
              onChange={(e) =>
                setDraft((p) => ({ ...p, position: e.target.value }))
              }
            />
          </label>
          <label>
            {t('timeout')}
            <Input
              type='number'
              min={1}
              max={3600000}
              value={draft.timeout}
              onChange={(e) =>
                setDraft((p) => ({ ...p, timeout: e.target.value }))
              }
            />
          </label>
        </div>
        <p className='text-muted-foreground text-sm'>{t('positionHint')}</p>
        <p className='text-muted-foreground text-sm'>{t('timeoutHint')}</p>
        <label>
          {t('config')}
          <Textarea
            rows={7}
            value={draft.config}
            onChange={(e) =>
              setDraft((p) => ({ ...p, config: e.target.value }))
            }
          />
        </label>
        {draft.onError === 'RETRY' && (
          <p className='text-muted-foreground text-sm'>{t('retryHint')}</p>
        )}
        {error && (
          <p role='alert' className='text-destructive'>
            {error}
          </p>
        )}
        <div className='flex gap-2'>
          <Button disabled={pending} onClick={handleSave}>
            {draft.id ? t('save') : t('append')}
          </Button>
          {draft.id && (
            <Button
              variant='outline'
              onClick={() => {
                setDraft(stepDraft(steps));
                setError(undefined);
              }}
            >
              {t('back')}
            </Button>
          )}
        </div>
      </fieldset>
    </section>
  );
}
