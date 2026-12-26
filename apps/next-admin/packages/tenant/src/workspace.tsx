'use client';

import { useTranslations } from '@rustok/next-fluent/client';
import { useCallback, useRef, useState, type FormEvent } from 'react';
import { HttpError } from '@/shared/api/http';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import {
  useDashboardSessionScope,
  type DashboardSessionScope
} from '@/shared/hooks/use-dashboard-session-scope';
import { Button } from '@/shared/ui/shadcn/button';
import { Input } from '@/shared/ui/shadcn/input';
import { useAdminCapabilityDecisions } from '@/shared/lib/admin-capability-access';
import { rootTenantCapability } from './capability';
import {
  createTenant,
  listAssignments,
  listTenants,
  setAssignment,
  setTenantActive,
  type GrantCommand,
  type ModuleAssignment,
  type Tenant
} from './api';

export function TenantWorkspace() {
  const t = useTranslations('tenantRoot');
  const { scope, loading } = useDashboardSessionScope();
  const decision = useAdminCapabilityDecisions().get(rootTenantCapability);
  if (loading || decision?.status === 'pending')
    return <p role='status'>{t('loading')}</p>;
  if (!scope || decision?.status !== 'allowed')
    return <p role='alert'>{t('unavailable')}</p>;
  return <Workspace key={scope.key} scope={scope} />;
}

function Workspace({ scope }: { scope: DashboardSessionScope }) {
  const t = useTranslations('tenantRoot');
  const [page, setPage] = useState(1);
  const [selected, setSelected] = useState<string>();
  const [pending, setPending] = useState(false);
  const [assignmentPending, setAssignmentPending] = useState(false);
  const [error, setError] = useState<string>();
  const inFlight = useRef(false);
  const load = useCallback(() => listTenants(scope, page), [scope, page]);
  const tenants = useAdminQuery(load, { retainResultOnReload: false });

  async function mutate(command: () => Promise<void>) {
    if (inFlight.current || assignmentPending) return;
    inFlight.current = true;
    setPending(true);
    setError(undefined);
    try {
      await command();
    } catch (error) {
      setError(error instanceof Error ? error.message : t('unavailable'));
    } finally {
      tenants.reload();
      setPending(false);
      inFlight.current = false;
    }
  }

  function provision(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (inFlight.current) return;
    const form = event.currentTarget;
    const data = new FormData(form);
    const text = (field: string) => String(data.get(field) ?? '');
    void mutate(async () => {
      await createTenant(scope, {
        name: text('name').trim(),
        slug: text('slug').trim(),
        domain: text('domain').trim() || null,
        admin: {
          email: text('email').trim(),
          name: text('admin_name').trim(),
          password: text('password')
        }
      });
      form.reset();
    });
  }

  const snapshot =
    tenants.result.status === 'ready' ? tenants.result.data : undefined;
  const multi = snapshot?.active_profile === 'multi_tenant';
  const target = snapshot?.tenants.find(({ id }) => id === selected);
  return (
    <section className='space-y-5'>
      <h1 className='text-2xl font-semibold'>{t('title')}</h1>
      {error && <p role='alert'>{error}</p>}
      {tenants.result.status === 'loading' && (
        <p role='status'>{t('loading')}</p>
      )}
      {tenants.result.status === 'error' && (
        <p role='alert'>{tenants.result.message}</p>
      )}
      {snapshot && !multi && <p role='status'>{t('deployment')}</p>}
      {snapshot && multi && (
        <>
          <form onSubmit={provision} className='space-y-3'>
            <h2 className='text-lg font-semibold'>{t('create')}</h2>
            <fieldset
              disabled={pending || assignmentPending}
              className='grid gap-3 sm:grid-cols-2'
            >
              <label>
                {t('name')}
                <Input name='name' required />
              </label>
              <label>
                {t('slug')}
                <Input name='slug' required />
              </label>
              <label>
                {t('domain')}
                <Input
                  name='domain'
                  required={snapshot.routing_domain_required}
                />
              </label>
              <label>
                {t('adminName')}
                <Input name='admin_name' required />
              </label>
              <label>
                {t('adminEmail')}
                <Input name='email' type='email' required />
              </label>
              <label>
                {t('adminPassword')}
                <Input
                  name='password'
                  type='password'
                  autoComplete='new-password'
                  required
                />
              </label>
            </fieldset>
            <Button type='submit' disabled={pending || assignmentPending}>
              {t('create')}
            </Button>
          </form>
          <ul className='divide-y rounded-lg border'>
            {snapshot.tenants.map((tenant) => (
              <li
                key={tenant.id}
                className='flex flex-wrap items-center gap-3 p-3'
              >
                <div className='mr-auto'>
                  <p className='font-medium'>{tenant.name}</p>
                  <p className='text-muted-foreground text-sm'>
                    {[
                      tenant.slug,
                      tenant.domain,
                      tenant.is_active ? t('active') : t('paused')
                    ]
                      .filter(Boolean)
                      .join(' · ')}
                  </p>
                </div>
                <Button
                  variant='outline'
                  disabled={pending || assignmentPending}
                  onClick={() => setSelected(tenant.id)}
                >
                  {t('modules')}
                </Button>
                {tenant.id !== snapshot.root_tenant_id && (
                  <Button
                    variant='outline'
                    disabled={pending || assignmentPending}
                    onClick={() =>
                      void mutate(async () => {
                        await setTenantActive(scope, tenant);
                      })
                    }
                  >
                    {tenant.is_active ? t('pause') : t('resume')}
                  </Button>
                )}
              </li>
            ))}
          </ul>
          <div className='flex gap-2'>
            <Button
              variant='outline'
              disabled={page === 1 || pending || assignmentPending}
              onClick={() => {
                setSelected(undefined);
                setPage(page - 1);
              }}
            >
              {t('previous')}
            </Button>
            <Button
              variant='outline'
              disabled={
                page * 25 >= snapshot.total || pending || assignmentPending
              }
              onClick={() => {
                setSelected(undefined);
                setPage(page + 1);
              }}
            >
              {t('next')}
            </Button>
          </div>
          {target && (
            <Assignments
              key={target.id}
              scope={scope}
              tenant={target}
              disabled={pending}
              lockSelection={setAssignmentPending}
            />
          )}
        </>
      )}
    </section>
  );
}

function Assignments({
  scope,
  tenant,
  disabled,
  lockSelection
}: {
  scope: DashboardSessionScope;
  tenant: Tenant;
  disabled: boolean;
  lockSelection: (locked: boolean) => void;
}) {
  const t = useTranslations('tenantRoot');
  const [retry, setRetry] = useState<GrantCommand>();
  const [error, setError] = useState<string>();
  const [pending, setPending] = useState(false);
  const inFlight = useRef(false);
  const load = useCallback(
    () => listAssignments(scope, tenant.id),
    [scope, tenant.id]
  );
  const assignments = useAdminQuery(load, { retainResultOnReload: false });

  async function submit(command: GrantCommand) {
    if (inFlight.current || disabled) return;
    inFlight.current = true;
    lockSelection(true);
    setPending(true);
    setError(undefined);
    setRetry(command);
    try {
      await setAssignment(scope, command);
      setRetry(undefined);
      lockSelection(false);
      assignments.reload();
    } catch (error) {
      setError(error instanceof Error ? error.message : t('unavailable'));
      if (
        error instanceof HttpError &&
        [400, 404, 409, 422].includes(error.status)
      ) {
        setRetry(undefined);
        lockSelection(false);
        assignments.reload();
      }
    } finally {
      setPending(false);
      inFlight.current = false;
    }
  }

  function toggle(assignment: ModuleAssignment) {
    const { allowed, revision, module_slug: slug } = assignment.grant;
    if (retry || !Number.isSafeInteger(revision + 1) || revision < 0) return;
    void submit({
      tenantId: tenant.id,
      slug,
      input: {
        allowed: !allowed,
        expected_revision: revision,
        idempotency_key: crypto.randomUUID()
      }
    });
  }

  return (
    <section className='space-y-3 rounded-lg border p-4'>
      <h2 className='text-lg font-semibold'>
        {t('modules')} · {tenant.name}
      </h2>
      <p className='text-muted-foreground text-sm'>{tenant.id}</p>
      {error && <p role='alert'>{error}</p>}
      {retry && (
        <Button
          disabled={disabled || pending}
          onClick={() => void submit(retry)}
        >
          {t('retry')}
        </Button>
      )}
      {assignments.result.status === 'loading' && (
        <p role='status'>{t('loading')}</p>
      )}
      {assignments.result.status === 'error' && (
        <p role='alert'>{assignments.result.message}</p>
      )}
      {assignments.result.status === 'ready' && (
        <ul className='divide-y'>
          {assignments.result.data.map((assignment) => {
            const { grant, effective } = assignment;
            const intent =
              assignment.tenant_enabled === null
                ? t(assignment.default_enabled ? 'defaultOn' : 'defaultOff')
                : t(assignment.tenant_enabled ? 'requestedOn' : 'requestedOff');
            return (
              <li
                key={grant.module_slug}
                className='flex flex-wrap items-center gap-3 py-3'
              >
                <div className='mr-auto'>
                  <p className='font-medium'>{grant.module_slug}</p>
                  <p className='text-muted-foreground text-sm'>
                    {[
                      grant.allowed ? t('allowed') : t('denied'),
                      intent,
                      effective.enabled ? t('effectiveOn') : t('effectiveOff')
                    ].join(' · ')}
                  </p>
                  {effective.denialReasons.length > 0 && (
                    <p className='text-muted-foreground text-sm'>
                      {effective.denialReasons
                        .map(({ kind, moduleSlug }) =>
                          [kind, moduleSlug].filter(Boolean).join(' · ')
                        )
                        .join(', ')}
                    </p>
                  )}
                </div>
                <Button
                  variant='outline'
                  disabled={
                    disabled ||
                    pending ||
                    !!retry ||
                    !Number.isSafeInteger(grant.revision + 1)
                  }
                  onClick={() => toggle(assignment)}
                >
                  {grant.allowed ? t('revoke') : t('allow')}
                </Button>
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}
