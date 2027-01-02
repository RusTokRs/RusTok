'use client';
import { useTranslations } from '@rustok/next-fluent/client';

import { useCallback, useEffect, useRef, useState, useTransition } from 'react';
import Link from 'next/link';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { useRouter } from 'next/navigation';
import { useForm } from 'react-hook-form';
import { zodResolver } from '@hookform/resolvers/zod';
import { z } from '@/shared/lib/zod';
import { toast } from '@/shared/ui/toast/store';
import type { GqlOpts, WorkflowResponse } from '../api/workflows';
import { Input } from '@/shared/ui/shadcn/input';
import { Button } from '@/shared/ui/shadcn/button';
import { Textarea } from '@/shared/ui/shadcn/textarea';
import { WorkflowStepEditor } from '../components/workflow-step-editor';
import { VersionHistory } from '../components/version-history';
import { scenarioTriggerInput } from '../core/scenario-trigger';
import {
  createWorkflow,
  getWorkflow,
  updateWorkflow,
  listWorkflowVersions,
  activateWorkflow,
  pauseWorkflow,
  triggerWorkflow
} from '../api/workflows';

const schema = z.object({
  name: z.string().trim().min(1, 'Name is required'),
  description: z.string().optional(),
  triggerType: z.enum(['manual', 'event', 'cron', 'webhook']),
  triggerEventType: z.string().optional(),
  webhookSlug: z.string().optional(),
  webhookSecret: z.string().optional(),
  triggerCron: z.string().optional()
});

type FormValues = z.infer<typeof schema>;

export default function WorkflowFormPage({
  workflowId
}: {
  workflowId?: string;
}) {
  const { graphqlScope: opts, scope, loading } = useDashboardSessionScope();
  const load = useCallback(async () => {
    if (!opts) throw new Error('Sign in to edit workflows.');
    if (!workflowId) return null;
    const workflow = await getWorkflow(workflowId, opts);
    if (!workflow || workflow.triggerConfig.type === 'process') return null;
    return { workflow, versions: await listWorkflowVersions(workflowId, opts) };
  }, [opts, workflowId]);
  const { result, reload } = useAdminQuery(load, {
    retainResultOnReload: false
  });
  if (loading || result.status === 'loading')
    return <p role='status'>Loading workflow…</p>;
  if (result.status === 'error') return <p role='alert'>{result.message}</p>;
  if (!opts) return null;
  if (workflowId && !result.data) return <p>Workflow not found.</p>;

  return (
    <div key={scope?.key} className='space-y-8'>
      <WorkflowForm
        reload={reload}
        key={JSON.stringify([scope?.key, workflowId])}
        workflow={result.data?.workflow}
        opts={opts}
      />
      {result.data && (
        <>
          <WorkflowStepEditor
            workflowId={result.data.workflow.id}
            steps={result.data.workflow.steps}
            cron={result.data.workflow.triggerConfig.type === 'cron'}
            opts={opts}
            reload={reload}
          />
          <VersionHistory
            workflowId={result.data.workflow.id}
            versions={result.data.versions}
            opts={opts}
            onRestored={reload}
          />
        </>
      )}
    </div>
  );
}

interface WorkflowFormProps {
  workflow?: WorkflowResponse;
  opts: GqlOpts;
  reload: () => void;
}

function WorkflowForm({ workflow, opts, reload }: WorkflowFormProps) {
  const t = useTranslations('automation');
  const router = useRouter();
  const [payload, setPayload] = useState('{}');
  const [running, start] = useTransition();
  const live = useRef(true);
  useEffect(() => {
    live.current = true;
    return () => {
      live.current = false;
    };
  }, []);
  const isEdit = !!workflow;

  const defaultTriggerType = workflow
    ? (((workflow.triggerConfig as { type?: string })
        .type as FormValues['triggerType']) ?? 'manual')
    : 'manual';

  const {
    register,
    handleSubmit,
    watch,
    formState: { errors, isSubmitting }
  } = useForm<FormValues>({
    resolver: zodResolver(schema),
    defaultValues: {
      name: workflow?.name ?? '',
      description: workflow?.description ?? '',
      triggerType: defaultTriggerType,
      webhookSlug: workflow?.webhookSlug ?? '',
      triggerEventType:
        (workflow?.triggerConfig as { event_type?: string })?.event_type ?? '',
      triggerCron:
        (workflow?.triggerConfig as { expression?: string })?.expression ?? ''
    }
  });

  const triggerType = watch('triggerType');

  async function onSubmit(values: FormValues) {
    const prepared = scenarioTriggerInput(values, workflow);
    if (!prepared.ok) {
      toast.error(t(prepared.error));
      return;
    }
    try {
      const { triggerConfig, ...webhook } = prepared.input;
      if (isEdit && workflow) {
        await updateWorkflow(
          workflow.id,
          {
            name: values.name,
            description: values.description,
            triggerConfig,
            ...webhook
          },
          opts
        );
        if (!live.current) return;
        toast.success('Workflow updated');
        reload();
      } else {
        const id = await createWorkflow(
          {
            name: values.name,
            description: values.description,
            triggerConfig,
            ...webhook
          },
          opts
        );
        if (!live.current) return;
        toast.success('Workflow created');
        router.push(`/dashboard/automation/${id}`);
      }
    } catch {
      if (!live.current) return;
      toast.error(
        isEdit ? 'Failed to update workflow' : 'Failed to create workflow'
      );
    }
  }

  return (
    <div className='max-w-lg space-y-6'>
      <h1 className='text-2xl font-bold'>{isEdit ? t('edit') : t('new')}</h1>
      <form onSubmit={handleSubmit(onSubmit)} className='space-y-4'>
        <div>
          <label className='mb-1 block text-sm font-medium'>{t('name')}</label>
          <Input
            {...register('name')}
            className='w-full rounded border px-3 py-2 text-sm'
            placeholder='My workflow'
          />
          {errors.name && (
            <p className='mt-1 text-xs text-red-500'>{errors.name.message}</p>
          )}
        </div>

        <div>
          <label className='mb-1 block text-sm font-medium'>
            {t('description')}
          </label>
          <Textarea
            {...register('description')}
            className='w-full rounded border px-3 py-2 text-sm'
            rows={3}
            placeholder='Optional description'
          />
        </div>

        <div>
          <label className='mb-1 block text-sm font-medium'>
            {t('trigger')}
          </label>
          <select
            {...register('triggerType')}
            className='w-full rounded border px-3 py-2 text-sm'
          >
            <option value='manual'>{t('manual')}</option>
            <option value='event'>{t('event')}</option>
            <option value='cron'>{t('cron')}</option>
            <option value='webhook'>{t('webhook')}</option>
          </select>
        </div>

        {triggerType === 'webhook' && (
          <>
            <label>
              {t('slug')}
              <Input required {...register('webhookSlug')} />
            </label>
            <label>
              {t('secret')}
              <Input
                type='password'
                autoComplete='new-password'
                required={
                  !workflow?.webhookSlug ||
                  watch('webhookSlug')?.trim() !== workflow.webhookSlug
                }
                {...register('webhookSecret')}
              />
            </label>
            <p className='text-muted-foreground text-sm'>{t('secretHint')}</p>
          </>
        )}
        {triggerType !== 'webhook' && workflow?.webhookSlug && (
          <p className='text-muted-foreground text-sm'>{t('revokeHint')}</p>
        )}
        {triggerType === 'event' && (
          <div>
            <label className='mb-1 block text-sm font-medium'>
              {t('eventType')}
            </label>
            <Input
              {...register('triggerEventType')}
              className='w-full rounded border px-3 py-2 font-mono text-sm'
              placeholder='blog.post.published'
            />
          </div>
        )}

        {triggerType === 'cron' && (
          <div>
            <label className='mb-1 block text-sm font-medium'>
              {t('cronExpression')}
            </label>
            <Input
              {...register('triggerCron')}
              className='w-full rounded border px-3 py-2 font-mono text-sm'
              placeholder='0 0 * * * *'
            />
          </div>
        )}

        <div className='flex gap-3 pt-2'>
          <Button
            type='submit'
            disabled={isSubmitting}
            className='bg-primary text-primary-foreground rounded px-4 py-2 text-sm font-medium disabled:opacity-50'
          >
            {isSubmitting ? 'Saving...' : isEdit ? t('save') : t('new')}
          </Button>
          <Button
            type='button'
            onClick={() => router.back()}
            className='hover:bg-muted rounded border px-4 py-2 text-sm'
          >
            {t('back')}
          </Button>
        </div>
      </form>
      {workflow && (
        <div className='flex flex-wrap gap-3'>
          <Button variant='outline' asChild>
            <Link href={`/dashboard/workflows/${workflow.id}`}>
              {t('journal')}
            </Link>
          </Button>
          <Button
            disabled={running || isSubmitting}
            onClick={() =>
              start(async () => {
                try {
                  await (
                    workflow.status === 'ACTIVE'
                      ? pauseWorkflow
                      : activateWorkflow
                  )(workflow.id, opts);
                  if (live.current) reload();
                } catch {
                  if (live.current) toast.error('Status change failed');
                }
              })
            }
          >
            {workflow.status === 'ACTIVE' ? t('pause') : t('activate')}
          </Button>
          {workflow.status === 'ACTIVE' &&
            workflow.triggerConfig.type === 'manual' && (
              <>
                <label>
                  {t('payload')}
                  <Textarea
                    value={payload}
                    onChange={(e) => setPayload(e.target.value)}
                  />
                </label>
                <Button
                  disabled={running || isSubmitting}
                  onClick={() =>
                    start(async () => {
                      try {
                        const data = JSON.parse(payload);
                        if (
                          !data ||
                          Array.isArray(data) ||
                          typeof data !== 'object'
                        )
                          throw new Error('Expected JSON object');
                        const execution = await triggerWorkflow(
                          workflow.id,
                          data,
                          false,
                          opts
                        );
                        if (!live.current) return;
                        toast.success(`${t('execution')}: ${execution}`);
                        reload();
                      } catch {
                        if (live.current) toast.error('Run failed');
                      }
                    })
                  }
                >
                  {t('run')}
                </Button>
              </>
            )}
        </div>
      )}
    </div>
  );
}
