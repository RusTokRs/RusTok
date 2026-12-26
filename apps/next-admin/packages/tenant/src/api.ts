import {
  notifyAdminSessionState,
  RUSTOK_EXPECTED_SESSION_ID_HEADER
} from '@/shared/api/auth-session';
import { HttpError, readHttpError } from '@/shared/api/http';
import type { DashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';

export interface Tenant {
  id: string;
  slug: string;
  name: string;
  domain: string | null;
  is_active: boolean;
}

export interface TenantPage {
  root_tenant_id: string;
  active_profile: 'single_tenant' | 'multi_tenant' | 'development';
  routing_domain_required: boolean;
  tenants: Tenant[];
  total: number;
}

export interface Grant {
  module_slug: string;
  allowed: boolean;
  revision: number;
}

export interface ModuleAssignment {
  grant: Grant;
  tenant_enabled: boolean | null;
  default_enabled: boolean;
  effective: {
    enabled: boolean;
    denialReasons: { kind: string; moduleSlug?: string }[];
  };
}

export interface GrantCommand {
  tenantId: string;
  slug: string;
  input: {
    allowed: boolean;
    expected_revision: number;
    idempotency_key: string;
  };
}

interface ProvisionTenant {
  name: string;
  slug: string;
  domain: string | null;
  admin: { email: string; name: string; password: string };
}

async function request(
  scope: DashboardSessionScope,
  path: string,
  method = 'GET',
  input?: unknown
): Promise<Response> {
  const response = await fetch(`/api/rustok/root-tenants${path}`, {
    method,
    headers: {
      'content-type': 'application/json',
      'x-tenant-slug': scope.tenantSlug,
      'x-tenant-id': scope.tenantId,
      [RUSTOK_EXPECTED_SESSION_ID_HEADER]: scope.sessionId
    },
    credentials: 'same-origin',
    redirect: 'error',
    cache: 'no-store',
    body: input === undefined ? undefined : JSON.stringify(input)
  });
  if (!response.ok) {
    notifyAdminSessionState(response, scope.sessionId);
    throw await readHttpError(
      response,
      `Tenant request failed (${response.status})`
    );
  }
  return response;
}

async function requestJson<T>(
  scope: DashboardSessionScope,
  path: string,
  method?: string,
  input?: unknown
): Promise<T> {
  const response = await request(scope, path, method, input);
  return response.json() as Promise<T>;
}

export async function hasRootAccess(scope: DashboardSessionScope) {
  try {
    return (await request(scope, '/access')).status === 204;
  } catch (error) {
    if (error instanceof HttpError && [401, 403].includes(error.status))
      return false;
    throw error;
  }
}

export async function listTenants(scope: DashboardSessionScope, page: number) {
  const result = await requestJson<TenantPage>(
    scope,
    `?page=${page}&per_page=25`
  );
  if (result.root_tenant_id !== scope.tenantId) {
    throw new Error('The Root Tenant observation does not match this session.');
  }
  return result;
}

export function createTenant(
  scope: DashboardSessionScope,
  input: ProvisionTenant
) {
  return requestJson<{ tenant: Tenant }>(scope, '', 'POST', input);
}

export function setTenantActive(scope: DashboardSessionScope, tenant: Tenant) {
  return requestJson<Tenant>(
    scope,
    `/${encodeURIComponent(tenant.id)}/active`,
    'PUT',
    {
      is_active: !tenant.is_active
    }
  );
}

export function listAssignments(
  scope: DashboardSessionScope,
  tenantId: string
) {
  return requestJson<ModuleAssignment[]>(
    scope,
    `/${encodeURIComponent(tenantId)}/modules`
  );
}

export async function setAssignment(
  scope: DashboardSessionScope,
  command: GrantCommand
) {
  const tenant = encodeURIComponent(command.tenantId);
  const slug = encodeURIComponent(command.slug);
  const result = await requestJson<Grant>(
    scope,
    `/${tenant}/modules/${slug}`,
    'PUT',
    command.input
  );
  if (
    result.module_slug !== command.slug ||
    result.allowed !== command.input.allowed ||
    !Number.isSafeInteger(result.revision) ||
    result.revision !== command.input.expected_revision + 1
  ) {
    throw new Error('The assignment receipt could not be confirmed.');
  }
  return result;
}
