import { graphqlRequest } from '@/lib/graphql';

export interface GqlOpts {
  expectedSessionId?: string | null;
  tenantSlug?: string | null;
  tenantId?: string | null;
}

export interface CacheHealthPayload {
  redisConfigured: boolean;
  redisHealthy: boolean;
  redisError: string | null;
  backend: string;
}

export interface CacheDeploymentStatus {
  backend: 'memory' | 'redis';
  source: 'configuration' | 'environment' | 'default';
  restartRequired: boolean;
}

export const CACHE_HEALTH_QUERY = `
query CacheHealth {
  cacheHealth {
    redisConfigured
    redisHealthy
    redisError
    backend
  }
}
`;

export const CACHE_DEPLOYMENT_STATUS_QUERY = `
query CacheDeploymentStatus {
  cacheDeploymentStatus {
    backend
    source
    restartRequired
  }
}
`;

export async function getCacheHealth(
  opts: GqlOpts = {}
): Promise<CacheHealthPayload> {
  const data = await graphqlRequest<
    Record<string, never>,
    { cacheHealth: CacheHealthPayload }
  >(CACHE_HEALTH_QUERY, {}, undefined, opts.tenantSlug, {
    tenantId: opts.tenantId,
    expectedSessionId: opts.expectedSessionId
  });
  return data.cacheHealth;
}

export async function getCacheDeploymentStatus(
  opts: GqlOpts = {}
): Promise<CacheDeploymentStatus> {
  const data = await graphqlRequest<
    Record<string, never>,
    { cacheDeploymentStatus: CacheDeploymentStatus }
  >(CACHE_DEPLOYMENT_STATUS_QUERY, {}, undefined, opts.tenantSlug, {
    tenantId: opts.tenantId,
    expectedSessionId: opts.expectedSessionId
  });
  const status = data.cacheDeploymentStatus;
  if (
    !status ||
    (status.backend !== 'memory' && status.backend !== 'redis') ||
    (status.source !== 'configuration' &&
      status.source !== 'environment' &&
      status.source !== 'default') ||
    typeof status.restartRequired !== 'boolean'
  ) {
    throw new TypeError('Invalid Cache deployment status');
  }
  return status;
}
