import {
  notifyAdminSessionState,
  RUSTOK_EXPECTED_SESSION_ID_HEADER
} from './auth-session';
import { graphqlRequest, type GqlOpts } from './graphql';
import { readHttpError } from './http';
export type { GqlOpts };

export interface ModuleInfo {
  moduleSlug: string;
  name: string;
  description: string;
  version: string;
  kind: 'core' | 'optional';
  dependencies: string[];
  enabled: boolean;
  lifecycleRevision: number;
  ownership: string;
  trustLevel: string;
  recommendedAdminSurfaces: string[];
  showcaseAdminSurfaces: string[];
}

export interface ModuleDeploymentSurface {
  id: string;
  stack: string | null;
  publicOrigin: string | null;
  configuredStandalone: boolean;
}

export interface ModuleDeployment {
  compositionRevision: number;
  hostMode: string | null;
  hostProfile: string | null;
  configuredProfile: string;
  embeddedAdmin: boolean | null;
  embeddedStorefront: boolean | null;
  admin: ModuleDeploymentSurface;
  storefronts: ModuleDeploymentSurface[];
}

export interface InstalledModule {
  slug: string;
  source: string;
  crateName: string;
  version?: string | null;
  required: boolean;
  dependencies: string[];
}

export interface TenantModule {
  moduleSlug: string;
  enabled: boolean;
  settings: string;
  revision: number;
}

export interface ModuleSettingField {
  key: string;
  type: string;
  options: unknown[];
  description?: string | null;
  defaultValue?: unknown;
  requiredModules?: string[];
}

export interface MarketplaceModule {
  slug: string;
  name: string;
  latestVersion: string;
  description: string;
  source: string;
  kind: 'core' | 'optional';
  category: string;
  crateName: string;
  dependencies: string[];
  ownership: string;
  trustLevel: string;
  rustokMinVersion?: string | null;
  rustokMaxVersion?: string | null;
  publisher?: string | null;
  checksumSha256?: string | null;
  signaturePresent: boolean;
  versions: MarketplaceModuleVersion[];
  compatible: boolean;
  recommendedAdminSurfaces: string[];
  showcaseAdminSurfaces: string[];
  installed: boolean;
  installedVersion?: string | null;
  updateAvailable: boolean;
  registryLifecycle?: {
    latestRequest?: { id: string; revision: number; status: string } | null;
    latestRelease?: {
      revision: number;
      version: string;
      status: string;
      publishedAt?: string;
      yankedAt?: string | null;
    } | null;
    ownerBinding?: {
      revision: number;
      owner: string;
      updatedAt: string;
    } | null;
    governanceActions: RegistryGovernanceAction[];
  } | null;
}

export interface MarketplaceModuleVersion {
  version: string;
  changelog?: string | null;
  yanked: boolean;
  publishedAt?: string | null;
  checksumSha256?: string | null;
  signaturePresent: boolean;
}

export interface MarketplaceRegistryFreshness {
  registryId: string;
  status: 'UNKNOWN' | 'READY' | 'DEGRADED';
  lastSuccessUnixMs?: number | null;
  consecutiveFailures: number;
}

export interface BuildJob {
  id: string;
  status: string;
  stage: string;
  progress: number;
  profile: string;
  manifestRef: string;
  manifestHash: string;
  modulesDelta: string;
  requestedBy: string;
  logsUrl?: string | null;
  errorMessage?: string | null;
  reason?: string | null;
  startedAt?: string | null;
  createdAt: string;
  updatedAt: string;
  finishedAt?: string | null;
}

interface BuildOrchestrationSnapshot {
  activeBuild: BuildJob | null;
  buildHistory: BuildJob[];
  marketplaceModules: MarketplaceModule[];
}

export type ModuleTransitionState =
  | 'PREFLIGHTING'
  | 'FENCED'
  | 'PRESTAGING'
  | 'ACTIVATING'
  | 'OBSERVING'
  | 'POINT_OF_NO_RETURN'
  | 'RECOVERED_TO_PREDECESSOR'
  | 'CONVERGED'
  | 'INTERVENTION_REQUIRED';

export interface ModuleTransitionCheckpoint {
  operationId: string;
  revision: number;
  moduleSlug: string;
  tenantId?: string | null;
  predecessorDigest?: string | null;
  candidateDigest: string;
  state: ModuleTransitionState;
  stateDetails?: string | null;
  securityEpoch: number;
  recoveryAttemptCount: number;
  createdAt: string;
  updatedAt: string;
}

export interface RetentionHold {
  holdId: string;
  targetType: string;
  targetIdentity: string;
  kind: string;
  createdAt: string;
}

export interface ArtifactRollback {
  operationId: string;
  sourceInstallationId: string;
  targetInstallationId: string;
  sourceRevision: number;
  targetRevision: number;
}

export interface ModuleOperationRecoveryPlan {
  operationId: string;
  tenantId: string;
  moduleSlug: string;
  requestedEnabled: boolean;
  previousEffectiveEnabled: boolean;
  status: string;
  issue: string;
  retryable: boolean;
  recommendedAction: string;
  correlationId: string;
  requestedBy: string;
  errorMessage?: string | null;
}

export interface RegistryMutationResult {
  action: string;
  dry_run: boolean;
  accepted: boolean;
  request_id?: string | null;
  status?: string | null;
  resultingRequestRevision?: number | null;
  slug: string;
  version: string;
  warnings: string[];
  errors: string[];
  next_step?: string | null;
}

export interface RegistryFollowUpGate {
  key: string;
  status: string;
  detail?: string | null;
  updatedAt: string;
}

export interface RegistryValidationStage {
  key: string;
  status: string;
  detail?: string | null;
  attemptNumber: number;
  updatedAt: string;
  startedAt?: string | null;
  finishedAt?: string | null;
}

export interface RegistryGovernanceAction {
  key: string;
  reasonRequired: boolean;
  reasonCodeRequired: boolean;
  reasonCodes: string[];
  destructive: boolean;
}

export interface RegistryPublishStatusContract {
  request_id: string;
  revision: number;
  attachmentRevision: number | null;
  slug: string;
  version: string;
  artifactOrigin: string;
  status: string;
  accepted: boolean;
  warnings: string[];
  errors: string[];
  followUpGates: RegistryFollowUpGate[];
  validationStages: RegistryValidationStage[];
  approvalOverrideRequired: boolean;
  approvalPublisherId: string | null;
  approvalOverrideReasonCodes: string[];
  governanceActions: RegistryGovernanceAction[];
  next_step?: string | null;
}

export const REGISTRY_OWNER_TRANSFER_REASON_CODES = [
  'maintenance_handoff',
  'team_restructure',
  'publisher_rotation',
  'security_emergency',
  'governance_override',
  'other'
] as const;

export const REGISTRY_YANK_REASON_CODES = [
  'security',
  'legal',
  'malware',
  'critical_regression',
  'rollback',
  'other'
] as const;

const MODULE_NAVIGATION_PAGE_LIMIT = 100;
const MODULE_NAVIGATION_QUERY = `
query ModuleNavigation($pagination: PaginationInput!, $snapshot: String) {
  moduleNavigation(pagination: $pagination, snapshot: $snapshot) {
    enabledSlugs
    snapshot
    pageInfo { totalCount hasNextPage }
  }
}
`;

const BUILD_JOB_FIELDS = `
  id
  status
  stage
  progress
  profile
  manifestRef
  manifestHash
  modulesDelta
  requestedBy
  reason
  logsUrl
  errorMessage
  startedAt
  createdAt
  updatedAt
  finishedAt
`;

const MODULE_REGISTRY_QUERY = `
query ModuleRegistry($offset: Int!, $limit: Int!, $snapshot: String) {
  moduleRegistry(offset: $offset, limit: $limit, snapshot: $snapshot) {
    snapshot
    totalCount
    rows {
      moduleSlug
      name
      description
      version
      kind
      dependencies
      enabled
      lifecycleRevision
      ownership
      trustLevel
      recommendedAdminSurfaces
      showcaseAdminSurfaces
    }
  }
}
`;

const INSTALLED_MODULES_QUERY = `
query InstalledModules($offset: Int!, $limit: Int!, $snapshot: String) {
  installedModules(offset: $offset, limit: $limit, snapshot: $snapshot) {
    snapshot
    totalCount
    rows {
      slug
      source
      crateName
      version
      required
      dependencies
    }
  }
}
`;

const TENANT_MODULE_SETTINGS_QUERY = `
query TenantModuleSettings($slug: String!) {
  tenantModuleSettings(moduleSlug: $slug) {
    moduleSlug
    enabled
    settings
    revision
  }
  marketplaceModule(slug: $slug) {
    slug
    settingsSchema {
      key
      type
      options
      description
      defaultValue
      requiredModules
    }
  }
}
`;

const TENANT_MODULES_QUERY = `
query TenantModules($offset: Int!, $limit: Int!, $snapshot: String) {
  tenantModules(offset: $offset, limit: $limit, snapshot: $snapshot) {
    snapshot
    totalCount
    rows {
      moduleSlug
      enabled
      settings
      revision
    }
  }
}
`;

const MODULE_DEPLOYMENT_QUERY = `
query ModuleDeployment {
  moduleDeployment {
    compositionRevision
    hostMode
    hostProfile
    configuredProfile
    embeddedAdmin
    embeddedStorefront
    admin { id stack publicOrigin configuredStandalone }
    storefronts { id stack publicOrigin configuredStandalone }
  }
}
`;

const MODULE_COMPOSITION_SNAPSHOT_QUERY = `
query ModuleCompositionSnapshot {
  moduleCompositionSnapshot {
    revision
  }
}
`;

const MARKETPLACE_QUERY = `
query Marketplace(
  $search: String
  $category: String
  $source: String
  $trustLevel: String
  $onlyCompatible: Boolean
  $installedOnly: Boolean
) {
  marketplace(
    search: $search
    category: $category
    source: $source
    trustLevel: $trustLevel
    onlyCompatible: $onlyCompatible
    installedOnly: $installedOnly
  ) {
    slug
    name
    latestVersion
    description
    source
    kind
    category
    crateName
    dependencies
    ownership
    trustLevel
    rustokMinVersion
    rustokMaxVersion
    publisher
    checksumSha256
    signaturePresent
    versions {
      version
      changelog
      yanked
      publishedAt
      checksumSha256
      signaturePresent
    }
    compatible
    recommendedAdminSurfaces
    showcaseAdminSurfaces
    installed
    installedVersion
    updateAvailable
    registryLifecycle {
      latestRequest { id revision status }
      latestRelease { revision version status }
      governanceActions { key reasonRequired reasonCodeRequired reasonCodes destructive }
    }
  }
}
`;

const MARKETPLACE_MODULE_QUERY = `
query MarketplaceModule($slug: String!) {
  marketplaceModule(slug: $slug) {
    slug
    name
    latestVersion
    description
    source
    kind
    category
    crateName
    dependencies
    ownership
    trustLevel
    rustokMinVersion
    rustokMaxVersion
    publisher
    checksumSha256
    signaturePresent
    versions {
      version
      changelog
      yanked
      publishedAt
      checksumSha256
      signaturePresent
    }
    compatible
    recommendedAdminSurfaces
    showcaseAdminSurfaces
    installed
    installedVersion
    updateAvailable
    registryLifecycle {
      latestRequest { id revision status }
      latestRelease { revision version status publishedAt yankedAt }
      ownerBinding { revision owner updatedAt }
      governanceActions { key reasonRequired reasonCodeRequired reasonCodes destructive }
    }
  }
}
`;

const MARKETPLACE_REGISTRY_FRESHNESS_QUERY = `
query MarketplaceRegistryFreshness {
  marketplaceRegistryFreshness {
    registryId
    status
    lastSuccessUnixMs
    consecutiveFailures
  }
}
`;

const ACTIVE_BUILD_QUERY = `
query ActiveBuild {
  activeBuild {
${BUILD_JOB_FIELDS}
  }
}
`;

const BUILD_HISTORY_QUERY = `
query BuildHistory($limit: Int!, $offset: Int!) {
  buildHistory(limit: $limit, offset: $offset) {
${BUILD_JOB_FIELDS}
  }
}
`;

const TOGGLE_MODULE_MUTATION = `
mutation ToggleModule($moduleSlug: String!, $enabled: Boolean!, $expectedRevision: Int!, $idempotencyKey: UUID!) {
  toggleModule(moduleSlug: $moduleSlug, enabled: $enabled, expectedRevision: $expectedRevision, idempotencyKey: $idempotencyKey) {
    moduleSlug
    enabled
    settings
    revision
  }
}
`;

const UPDATE_MODULE_SETTINGS_MUTATION = `
mutation UpdateModuleSettings($moduleSlug: String!, $settings: String!, $expectedRevision: Int!, $idempotencyKey: UUID!) {
  updateModuleSettings(moduleSlug: $moduleSlug, settings: $settings, expectedRevision: $expectedRevision, idempotencyKey: $idempotencyKey) {
    moduleSlug
    enabled
    settings
    revision
  }
}
`;

const INSTALL_MODULE_MUTATION = `
mutation InstallModule($slug: String!, $version: String!, $expectedRevision: Int!, $idempotencyKey: UUID!) {
  installModule(slug: $slug, version: $version, expectedRevision: $expectedRevision, idempotencyKey: $idempotencyKey) {
${BUILD_JOB_FIELDS}
  }
}
`;

const UNINSTALL_MODULE_MUTATION = `
mutation UninstallModule($slug: String!, $expectedRevision: Int!, $idempotencyKey: UUID!) {
  uninstallModule(slug: $slug, expectedRevision: $expectedRevision, idempotencyKey: $idempotencyKey) {
${BUILD_JOB_FIELDS}
  }
}
`;

const UPGRADE_MODULE_MUTATION = `
mutation UpgradeModule($slug: String!, $version: String!, $expectedRevision: Int!, $idempotencyKey: UUID!) {
  upgradeModule(slug: $slug, version: $version, expectedRevision: $expectedRevision, idempotencyKey: $idempotencyKey) {
${BUILD_JOB_FIELDS}
  }
}
`;

const TRANSITION_CHECKPOINT_QUERY = `
query GetTransitionCheckpoint($opId: UUID!) {
  moduleTransitionCheckpoint(operationId: $opId) {
    operationId
    revision
    moduleSlug
    tenantId
    predecessorDigest
    candidateDigest
    state
    stateDetails
    securityEpoch
    recoveryAttemptCount
    createdAt
    updatedAt
  }
}
`;

const ACTIVE_MODULE_TRANSITIONS_QUERY = `
query ActiveModuleTransitions {
  activeModuleTransitions {
    operationId
    revision
    moduleSlug
    tenantId
    predecessorDigest
    candidateDigest
    state
    stateDetails
    securityEpoch
    recoveryAttemptCount
    createdAt
    updatedAt
  }
}
`;

const RETENTION_HOLDS_QUERY = `
query GetRetentionHolds {
  moduleRetentionHolds {
    holdId
    targetType
    targetIdentity
    kind
    createdAt
  }
}
`;

const FINALIZE_TRANSITION_MUTATION = `
mutation FinalizeTransition($opId: UUID!, $expectedRevision: Int!, $idempotencyKey: UUID!) {
  finalizeModuleTransition(operationId: $opId, expectedRevision: $expectedRevision, idempotencyKey: $idempotencyKey) {
    operationId
    revision
    moduleSlug
    tenantId
    predecessorDigest
    candidateDigest
    state
    stateDetails
    securityEpoch
    recoveryAttemptCount
    createdAt
    updatedAt
  }
}
`;

const ROLLBACK_TENANT_ARTIFACT_MUTATION = `
mutation RollbackTenantArtifact(
  $installationId: UUID!
  $expectedRevision: Int!
  $reason: String!
  $idempotencyKey: UUID!
  $targetCapabilityGrantRevision: Int!
) {
  rollbackTenantArtifact(
    installationId: $installationId
    expectedRevision: $expectedRevision
    reason: $reason
    idempotencyKey: $idempotencyKey
    targetCapabilityGrantRevision: $targetCapabilityGrantRevision
  ) {
    operationId
    sourceInstallationId
    targetInstallationId
    sourceRevision
    targetRevision
  }
}
`;

const ROLLBACK_MODULE_TRANSITION_MUTATION = `
mutation RollbackModuleTransition($operationId: UUID!, $expectedRevision: Int!, $reason: String!, $idempotencyKey: UUID!) {
  rollbackModuleTransition(operationId: $operationId, expectedRevision: $expectedRevision, reason: $reason, idempotencyKey: $idempotencyKey) {
    operationId sourceInstallationId targetInstallationId sourceRevision targetRevision
  }
}
`;

const MODULE_OPERATION_RECOVERY_PLAN_QUERY = `
query ModuleOperationRecoveryPlan($operationId: UUID!) {
  moduleOperationRecoveryPlan(operationId: $operationId) {
    operationId
    tenantId
    moduleSlug
    requestedEnabled
    previousEffectiveEnabled
    status
    issue
    retryable
    recommendedAction
    correlationId
    requestedBy
    errorMessage
  }
}
`;

const FAILED_MODULE_OPERATION_RECOVERY_PLANS_QUERY = `
query FailedModuleOperationRecoveryPlans($moduleSlug: String, $limit: Int) {
  failedModuleOperationRecoveryPlans(moduleSlug: $moduleSlug, limit: $limit) {
    operationId
    tenantId
    moduleSlug
    requestedEnabled
    previousEffectiveEnabled
    status
    issue
    retryable
    recommendedAction
    correlationId
    requestedBy
    errorMessage
  }
}
`;

const RETRY_FAILED_MODULE_OPERATION_POST_HOOK_MUTATION = `
mutation RetryFailedModuleOperationPostHook($operationId: UUID!, $idempotencyKey: UUID!, $expectedRevision: Int!) {
  retryFailedModuleOperationPostHook(operationId: $operationId, idempotencyKey: $idempotencyKey, expectedRevision: $expectedRevision) {
    operationId
    tenantId
    moduleSlug
    requestedEnabled
    previousEffectiveEnabled
    status
    issue
    retryable
    recommendedAction
    correlationId
    requestedBy
    errorMessage
  }
}
`;

const COMPENSATE_FAILED_MODULE_OPERATION_MUTATION = `
mutation CompensateFailedModuleOperation($operationId: UUID!, $idempotencyKey: UUID!, $expectedRevision: Int!) {
  compensateFailedModuleOperation(operationId: $operationId, idempotencyKey: $idempotencyKey, expectedRevision: $expectedRevision) {
    moduleSlug
    enabled
    settings
    revision
  }
}
`;

interface ModuleRegistryResponse {
  moduleRegistry: ModuleInventoryPage<ModuleInfo>;
}

interface ModuleNavigationResponse {
  moduleNavigation?: {
    enabledSlugs?: unknown;
    snapshot?: unknown;
    pageInfo?: { totalCount?: unknown; hasNextPage?: unknown };
  } | null;
}

interface InstalledModulesResponse {
  installedModules: ModuleInventoryPage<InstalledModule>;
}

interface TenantModulesResponse {
  tenantModules: ModuleInventoryPage<TenantModule>;
}

interface ModuleCompositionSnapshotResponse {
  moduleCompositionSnapshot: {
    revision: number;
  };
}

interface MarketplaceResponse {
  marketplace: MarketplaceModule[];
}

interface MarketplaceModuleResponse {
  marketplaceModule: MarketplaceModule | null;
}

interface MarketplaceRegistryFreshnessResponse {
  marketplaceRegistryFreshness: MarketplaceRegistryFreshness[];
}

interface ActiveBuildResponse {
  activeBuild: BuildJob | null;
}

interface BuildHistoryResponse {
  buildHistory: BuildJob[];
}

interface ToggleModuleResponse {
  toggleModule: TenantModule;
}

interface UpdateModuleSettingsResponse {
  updateModuleSettings: TenantModule;
}

interface InstallModuleResponse {
  installModule: BuildJob;
}

interface UninstallModuleResponse {
  uninstallModule: BuildJob;
}

interface UpgradeModuleResponse {
  upgradeModule: BuildJob;
}

interface ModuleTransitionCheckpointResponse {
  moduleTransitionCheckpoint: ModuleTransitionCheckpoint | null;
}

interface ActiveModuleTransitionsResponse {
  activeModuleTransitions: ModuleTransitionCheckpoint[];
}

interface ModuleRetentionHoldsResponse {
  moduleRetentionHolds: RetentionHold[];
}

interface FinalizeModuleTransitionResponse {
  finalizeModuleTransition: ModuleTransitionCheckpoint;
}

interface RollbackTenantArtifactResponse {
  rollbackTenantArtifact: ArtifactRollback;
}

interface RollbackModuleTransitionResponse {
  rollbackModuleTransition: ArtifactRollback;
}

interface ModuleOperationRecoveryPlanResponse {
  moduleOperationRecoveryPlan: ModuleOperationRecoveryPlan | null;
}

interface FailedModuleOperationRecoveryPlansResponse {
  failedModuleOperationRecoveryPlans: ModuleOperationRecoveryPlan[];
}

interface RetryFailedModuleOperationPostHookResponse {
  retryFailedModuleOperationPostHook: ModuleOperationRecoveryPlan;
}

interface CompensateFailedModuleOperationResponse {
  compensateFailedModuleOperation: TenantModule;
}

const MODULE_INVENTORY_PAGE_LIMIT = 100;
const MODULE_INVENTORY_SCAN_LIMIT = 1000;

interface ModuleInventoryPage<T> {
  rows: T[];
  snapshot: string;
  totalCount: number;
}

interface ModuleInventoryPageRequest {
  offset: number;
  limit: number;
  snapshot: string | null;
}

async function readModuleInventory<T>(
  load: (page: ModuleInventoryPageRequest) => Promise<ModuleInventoryPage<T>>,
  slug: (row: T) => string
): Promise<T[]> {
  const rows: T[] = [];
  const seen = new Set<string>();
  let snapshot: string | null = null;
  let totalCount: number | null = null;
  for (;;) {
    const page = await load({
      offset: rows.length,
      limit: MODULE_INVENTORY_PAGE_LIMIT,
      snapshot
    });
    if (
      !page ||
      !Array.isArray(page.rows) ||
      typeof page.snapshot !== 'string' ||
      !/^sha256:[a-f0-9]{64}$/.test(page.snapshot) ||
      !Number.isSafeInteger(page.totalCount) ||
      page.totalCount >= MODULE_INVENTORY_SCAN_LIMIT ||
      page.totalCount < rows.length ||
      page.rows.length !==
        Math.min(MODULE_INVENTORY_PAGE_LIMIT, page.totalCount - rows.length) ||
      (snapshot !== null && snapshot !== page.snapshot) ||
      (totalCount !== null && totalCount !== page.totalCount)
    ) {
      throw new Error('Module inventory is incomplete or changed');
    }
    for (const row of page.rows) {
      const value = row && slug(row);
      if (!isModuleSlug(value) || seen.has(value)) {
        throw new Error(
          'Module inventory contains an invalid or duplicate module'
        );
      }
      seen.add(value);
      rows.push(row);
    }
    if (rows.length === page.totalCount) return rows;
    snapshot = page.snapshot;
    totalCount = page.totalCount;
  }
}

export async function listModules(
  opts: GqlOpts = {}
): Promise<{ modules: ModuleInfo[] }> {
  const request = opts.graphql ?? graphqlRequest;
  const modules = await readModuleInventory(
    async (page) => {
      const data = await request<
        ModuleInventoryPageRequest,
        ModuleRegistryResponse
      >(MODULE_REGISTRY_QUERY, page, opts.token, opts.tenantSlug, {
        tenantId: opts.tenantId,
        expectedSessionId: opts.expectedSessionId
      });
      return data.moduleRegistry;
    },
    (row) => row.moduleSlug
  );
  return { modules };
}

function isModuleSlug(value: unknown): value is string {
  return (
    typeof value === 'string' &&
    value.length > 0 &&
    value.length <= 48 &&
    !/[^a-z0-9_]/.test(value) &&
    !value.startsWith('_') &&
    !value.endsWith('_')
  );
}

export async function fetchEnabledModules(
  opts: GqlOpts = {}
): Promise<string[]> {
  const request = opts.graphql ?? graphqlRequest;
  const { token, tenantSlug } = opts;
  const options = {
    locale: opts.locale,
    tenantId: opts.tenantId,
    graphqlUrl: opts.graphqlUrl,
    ...(opts.expectedSessionId != null
      ? { expectedSessionId: opts.expectedSessionId }
      : {})
  };
  const enabled: string[] = [];
  const seen = new Set<string>();
  let snapshot: string | null = null;
  let totalCount: number | null = null;

  for (;;) {
    const data: ModuleNavigationResponse = await request<
      {
        pagination: { offset: number; limit: number };
        snapshot: string | null;
      },
      ModuleNavigationResponse
    >(
      MODULE_NAVIGATION_QUERY,
      {
        pagination: {
          offset: enabled.length,
          limit: MODULE_NAVIGATION_PAGE_LIMIT
        },
        snapshot
      },
      token,
      tenantSlug,
      options
    );
    const batch = data?.moduleNavigation;
    const slugs = batch?.enabledSlugs;
    const fingerprint = batch?.snapshot;
    const total = batch?.pageInfo?.totalCount;
    const hasNext = batch?.pageInfo?.hasNextPage;
    if (
      !Array.isArray(slugs) ||
      typeof fingerprint !== 'string' ||
      fingerprint.length !== 71 ||
      !/^sha256:[0-9a-f]{64}$/.test(fingerprint) ||
      typeof total !== 'number' ||
      !Number.isSafeInteger(total) ||
      total < enabled.length ||
      (snapshot !== null &&
        (fingerprint !== snapshot || total !== totalCount)) ||
      slugs.length !==
        Math.min(MODULE_NAVIGATION_PAGE_LIMIT, total - enabled.length) ||
      hasNext !== enabled.length + slugs.length < total
    ) {
      throw new Error('Invalid module navigation snapshot');
    }
    for (const slug of slugs) {
      if (!isModuleSlug(slug) || seen.has(slug)) {
        throw new Error('Invalid module navigation slug');
      }
      seen.add(slug);
      enabled.push(slug);
    }
    if (!hasNext) return enabled;
    snapshot = fingerprint;
    totalCount = total;
  }
}

export async function listInstalledModules(
  opts: GqlOpts = {}
): Promise<InstalledModule[]> {
  const request = opts.graphql ?? graphqlRequest;
  return readModuleInventory(
    async (page) => {
      const data = await request<
        ModuleInventoryPageRequest,
        InstalledModulesResponse
      >(INSTALLED_MODULES_QUERY, page, opts.token, opts.tenantSlug, {
        tenantId: opts.tenantId,
        expectedSessionId: opts.expectedSessionId
      });
      return data.installedModules;
    },
    (row) => row.slug
  );
}

/** The exact owner read includes inherited settings before the first save. */
export async function getTenantModuleSettings(
  slug: string,
  opts: GqlOpts = {}
) {
  const { tenantModuleSettings, marketplaceModule } = await graphqlRequest<
    { slug: string },
    {
      tenantModuleSettings: TenantModule;
      marketplaceModule: {
        slug: string;
        settingsSchema: ModuleSettingField[];
      } | null;
    }
  >(TENANT_MODULE_SETTINGS_QUERY, { slug }, opts.token, opts.tenantSlug, {
    tenantId: opts.tenantId,
    expectedSessionId: opts.expectedSessionId
  });
  if (
    tenantModuleSettings?.moduleSlug !== slug ||
    (marketplaceModule && marketplaceModule.slug !== slug)
  ) {
    throw new Error(`Settings for ${slug} are unavailable`);
  }
  return {
    ...tenantModuleSettings,
    settingsSchema: marketplaceModule?.settingsSchema ?? []
  };
}

export async function listTenantModules(
  opts: GqlOpts = {}
): Promise<TenantModule[]> {
  const request = opts.graphql ?? graphqlRequest;
  return readModuleInventory(
    async (page) => {
      const data = await request<
        ModuleInventoryPageRequest,
        TenantModulesResponse
      >(TENANT_MODULES_QUERY, page, opts.token, opts.tenantSlug, {
        tenantId: opts.tenantId,
        expectedSessionId: opts.expectedSessionId
      });
      return data.tenantModules;
    },
    (row) => row.moduleSlug
  );
}

export async function getModuleDeployment(
  opts: GqlOpts = {}
): Promise<ModuleDeployment | null> {
  const data = await graphqlRequest<
    undefined,
    { moduleDeployment: ModuleDeployment | null }
  >(MODULE_DEPLOYMENT_QUERY, undefined, opts.token, opts.tenantSlug, {
    tenantId: opts.tenantId,
    expectedSessionId: opts.expectedSessionId
  });
  return data.moduleDeployment;
}

export async function getModuleCompositionSnapshot(
  opts: GqlOpts = {}
): Promise<{ revision: number }> {
  const data = await graphqlRequest<
    undefined,
    ModuleCompositionSnapshotResponse
  >(MODULE_COMPOSITION_SNAPSHOT_QUERY, undefined, opts.token, opts.tenantSlug, {
    tenantId: opts.tenantId,
    expectedSessionId: opts.expectedSessionId
  });
  return data.moduleCompositionSnapshot;
}

export async function listMarketplaceModules(
  search?: string,
  category?: string,
  source?: string,
  trustLevel?: string,
  onlyCompatible?: boolean,
  installedOnly?: boolean,
  opts: GqlOpts = {}
): Promise<MarketplaceModule[]> {
  const data = await graphqlRequest<
    {
      search?: string;
      category?: string;
      source?: string;
      trustLevel?: string;
      onlyCompatible?: boolean;
      installedOnly?: boolean;
    },
    MarketplaceResponse
  >(
    MARKETPLACE_QUERY,
    { search, category, source, trustLevel, onlyCompatible, installedOnly },
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
  return data.marketplace;
}

export async function getMarketplaceModule(
  slug: string,
  opts: GqlOpts = {}
): Promise<MarketplaceModule | null> {
  const data = await graphqlRequest<
    { slug: string },
    MarketplaceModuleResponse
  >(MARKETPLACE_MODULE_QUERY, { slug }, opts.token, opts.tenantSlug, {
    tenantId: opts.tenantId,
    expectedSessionId: opts.expectedSessionId
  });
  return data.marketplaceModule;
}

export async function listMarketplaceRegistryFreshness(
  opts: GqlOpts = {}
): Promise<MarketplaceRegistryFreshness[]> {
  const data = await graphqlRequest<
    undefined,
    MarketplaceRegistryFreshnessResponse
  >(
    MARKETPLACE_REGISTRY_FRESHNESS_QUERY,
    undefined,
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
  return data.marketplaceRegistryFreshness;
}

export async function getActiveBuild(
  opts: GqlOpts = {}
): Promise<BuildJob | null> {
  const data = await graphqlRequest<undefined, ActiveBuildResponse>(
    ACTIVE_BUILD_QUERY,
    undefined,
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
  return data.activeBuild;
}

export async function getBuildHistory(
  limit = 10,
  offset = 0,
  opts: GqlOpts = {}
): Promise<BuildJob[]> {
  const data = await graphqlRequest<
    { limit: number; offset: number },
    BuildHistoryResponse
  >(BUILD_HISTORY_QUERY, { limit, offset }, opts.token, opts.tenantSlug, {
    tenantId: opts.tenantId,
    expectedSessionId: opts.expectedSessionId
  });
  return data.buildHistory;
}

export async function getBuildOrchestrationSnapshot(
  opts: GqlOpts = {}
): Promise<BuildOrchestrationSnapshot> {
  const [activeBuild, buildHistory, marketplaceModules] = await Promise.all([
    getActiveBuild(opts),
    getBuildHistory(10, 0, opts),
    listMarketplaceModules(
      undefined,
      undefined,
      undefined,
      undefined,
      undefined,
      undefined,
      opts
    )
  ]);

  return {
    activeBuild,
    buildHistory,
    marketplaceModules
  };
}

export async function toggleModule(
  slug: string,
  enabled: boolean,
  expectedRevision: number,
  idempotencyKey: string,
  opts: GqlOpts = {}
): Promise<TenantModule> {
  const data = await (opts.graphql ?? graphqlRequest)<
    {
      moduleSlug: string;
      enabled: boolean;
      expectedRevision: number;
      idempotencyKey: string;
    },
    ToggleModuleResponse
  >(
    TOGGLE_MODULE_MUTATION,
    { moduleSlug: slug, enabled, expectedRevision, idempotencyKey },
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );

  const result = data.toggleModule;
  if (
    !result ||
    result.moduleSlug !== slug ||
    result.enabled !== enabled ||
    typeof result.settings !== 'string' ||
    !Number.isSafeInteger(result.revision) ||
    result.revision < expectedRevision
  ) {
    throw new Error(
      'Module toggle response is invalid or does not match the request'
    );
  }
  return result;
}

export async function updateModuleSettings(
  slug: string,
  settings: string,
  expectedRevision: number,
  idempotencyKey: string,
  opts: GqlOpts = {}
): Promise<TenantModule> {
  const data = await (opts.graphql ?? graphqlRequest)<
    {
      moduleSlug: string;
      settings: string;
      expectedRevision: number;
      idempotencyKey: string;
    },
    UpdateModuleSettingsResponse
  >(
    UPDATE_MODULE_SETTINGS_MUTATION,
    { moduleSlug: slug, settings, expectedRevision, idempotencyKey },
    opts.token,
    opts.tenantSlug,
    {
      locale: opts.locale,
      tenantId: opts.tenantId,
      graphqlUrl: opts.graphqlUrl,
      expectedSessionId: opts.expectedSessionId
    }
  );

  const result = data.updateModuleSettings;
  if (
    !result ||
    result.moduleSlug !== slug ||
    typeof result.settings !== 'string' ||
    typeof result.enabled !== 'boolean' ||
    !Number.isSafeInteger(result.revision) ||
    result.revision < expectedRevision
  ) {
    throw new Error(
      'Module settings response is invalid or does not match the request'
    );
  }
  return result;
}

export type ModuleDependencyAction = 'INSTALL' | 'UNINSTALL';

export interface ModuleDependencyPreview {
  revision: number;
  missingDependencies: string[];
  blockingDependents: string[];
  retainedDependencies: string[];
  blockedReason: string | null;
}

const MODULE_DEPENDENCY_PREVIEW_QUERY = `
query ModuleDependencyPreview($slug: String!, $action: ModuleDependencyAction!, $version: String) {
  moduleDependencyPreview(slug: $slug, action: $action, version: $version) {
    revision
    missingDependencies
    blockingDependents
    retainedDependencies
    blockedReason
  }
}
`;

export async function getModuleDependencyPreview(
  slug: string,
  action: ModuleDependencyAction,
  opts: GqlOpts,
  version?: string
): Promise<ModuleDependencyPreview> {
  const data = await graphqlRequest<
    { slug: string; action: ModuleDependencyAction; version?: string },
    { moduleDependencyPreview: ModuleDependencyPreview }
  >(
    MODULE_DEPENDENCY_PREVIEW_QUERY,
    { slug, action, version },
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
  return data.moduleDependencyPreview;
}

export async function installModule(
  slug: string,
  version: string,
  opts: GqlOpts = {},
  expectedRevision?: number,
  idempotencyKey?: string
): Promise<BuildJob> {
  const rev =
    expectedRevision ?? (await getModuleCompositionSnapshot(opts)).revision;
  const key = idempotencyKey ?? crypto.randomUUID();
  const data = await graphqlRequest<
    {
      slug: string;
      version: string;
      expectedRevision: number;
      idempotencyKey: string;
    },
    InstallModuleResponse
  >(
    INSTALL_MODULE_MUTATION,
    { slug, version, expectedRevision: rev, idempotencyKey: key },
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );

  return data.installModule;
}

export async function uninstallModule(
  slug: string,
  opts: GqlOpts = {},
  expectedRevision?: number,
  idempotencyKey?: string
): Promise<BuildJob> {
  const rev =
    expectedRevision ?? (await getModuleCompositionSnapshot(opts)).revision;
  const key = idempotencyKey ?? crypto.randomUUID();
  const data = await graphqlRequest<
    { slug: string; expectedRevision: number; idempotencyKey: string },
    UninstallModuleResponse
  >(
    UNINSTALL_MODULE_MUTATION,
    { slug, expectedRevision: rev, idempotencyKey: key },
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );

  return data.uninstallModule;
}

export async function upgradeModule(
  slug: string,
  version: string,
  opts: GqlOpts = {},
  expectedRevision?: number,
  idempotencyKey?: string
): Promise<BuildJob> {
  const rev =
    expectedRevision ?? (await getModuleCompositionSnapshot(opts)).revision;
  const key = idempotencyKey ?? crypto.randomUUID();
  const data = await graphqlRequest<
    {
      slug: string;
      version: string;
      expectedRevision: number;
      idempotencyKey: string;
    },
    UpgradeModuleResponse
  >(
    UPGRADE_MODULE_MUTATION,
    { slug, version, expectedRevision: rev, idempotencyKey: key },
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );

  return data.upgradeModule;
}

export async function getTransitionCheckpoint(
  operationId: string,
  opts: GqlOpts = {}
): Promise<ModuleTransitionCheckpoint | null> {
  const data = await graphqlRequest<
    { opId: string },
    ModuleTransitionCheckpointResponse
  >(
    TRANSITION_CHECKPOINT_QUERY,
    { opId: operationId },
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
  return data.moduleTransitionCheckpoint;
}

export async function listActiveModuleTransitions(
  opts: GqlOpts = {}
): Promise<ModuleTransitionCheckpoint[]> {
  const data = await graphqlRequest<undefined, ActiveModuleTransitionsResponse>(
    ACTIVE_MODULE_TRANSITIONS_QUERY,
    undefined,
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
  return data.activeModuleTransitions;
}

export async function listRetentionHolds(
  opts: GqlOpts = {}
): Promise<RetentionHold[]> {
  const data = await graphqlRequest<undefined, ModuleRetentionHoldsResponse>(
    RETENTION_HOLDS_QUERY,
    undefined,
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
  return data.moduleRetentionHolds;
}

export async function finalizeModuleTransition(
  operationId: string,
  expectedRevision: number,
  idempotencyKey: string,
  opts: GqlOpts = {}
): Promise<ModuleTransitionCheckpoint> {
  const data = await graphqlRequest<
    { opId: string; expectedRevision: number; idempotencyKey: string },
    FinalizeModuleTransitionResponse
  >(
    FINALIZE_TRANSITION_MUTATION,
    { opId: operationId, expectedRevision, idempotencyKey },
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
  return data.finalizeModuleTransition;
}

export async function rollbackTenantArtifact(
  installationId: string,
  expectedRevision: number,
  reason: string,
  targetCapabilityGrantRevision: number,
  idempotencyKey?: string,
  opts: GqlOpts = {}
): Promise<ArtifactRollback> {
  const key = idempotencyKey ?? crypto.randomUUID();
  const data = await graphqlRequest<
    {
      installationId: string;
      expectedRevision: number;
      reason: string;
      idempotencyKey: string;
      targetCapabilityGrantRevision: number;
    },
    RollbackTenantArtifactResponse
  >(
    ROLLBACK_TENANT_ARTIFACT_MUTATION,
    {
      installationId,
      expectedRevision,
      reason,
      idempotencyKey: key,
      targetCapabilityGrantRevision
    },
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
  return data.rollbackTenantArtifact;
}

export async function rollbackModuleTransition(
  operationId: string,
  expectedRevision: number,
  reason: string,
  idempotencyKey: string,
  opts: GqlOpts = {}
): Promise<ArtifactRollback> {
  const data = await graphqlRequest<
    {
      operationId: string;
      expectedRevision: number;
      reason: string;
      idempotencyKey: string;
    },
    RollbackModuleTransitionResponse
  >(
    ROLLBACK_MODULE_TRANSITION_MUTATION,
    { operationId, expectedRevision, reason, idempotencyKey },
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
  return data.rollbackModuleTransition;
}

export async function getModuleOperationRecoveryPlan(
  operationId: string,
  opts: GqlOpts = {}
): Promise<ModuleOperationRecoveryPlan | null> {
  const data = await graphqlRequest<
    { operationId: string },
    ModuleOperationRecoveryPlanResponse
  >(
    MODULE_OPERATION_RECOVERY_PLAN_QUERY,
    { operationId },
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
  return data.moduleOperationRecoveryPlan;
}

export async function listFailedModuleOperationRecoveryPlans(
  moduleSlug?: string,
  limit?: number,
  opts: GqlOpts = {}
): Promise<ModuleOperationRecoveryPlan[]> {
  const data = await graphqlRequest<
    { moduleSlug?: string; limit?: number },
    FailedModuleOperationRecoveryPlansResponse
  >(
    FAILED_MODULE_OPERATION_RECOVERY_PLANS_QUERY,
    { moduleSlug, limit },
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
  return data.failedModuleOperationRecoveryPlans;
}

export async function retryFailedModuleOperationPostHook(
  operationId: string,
  expectedRevision: number,
  idempotencyKey?: string,
  opts: GqlOpts = {}
): Promise<ModuleOperationRecoveryPlan> {
  const key = idempotencyKey ?? crypto.randomUUID();
  const data = await graphqlRequest<
    { operationId: string; expectedRevision: number; idempotencyKey: string },
    RetryFailedModuleOperationPostHookResponse
  >(
    RETRY_FAILED_MODULE_OPERATION_POST_HOOK_MUTATION,
    { operationId, expectedRevision, idempotencyKey: key },
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
  return data.retryFailedModuleOperationPostHook;
}

export async function compensateFailedModuleOperation(
  operationId: string,
  expectedRevision: number,
  idempotencyKey?: string,
  opts: GqlOpts = {}
): Promise<TenantModule> {
  const key = idempotencyKey ?? crypto.randomUUID();
  const data = await graphqlRequest<
    { operationId: string; expectedRevision: number; idempotencyKey: string },
    CompensateFailedModuleOperationResponse
  >(
    COMPENSATE_FAILED_MODULE_OPERATION_MUTATION,
    { operationId, expectedRevision, idempotencyKey: key },
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
  return data.compensateFailedModuleOperation;
}

/** The owner inventory lists admissions, not observed serving assignments. */
export interface ArtifactInstallationInventoryItem {
  installationId: string;
  scopeKind: 'tenant' | 'platform';
  slug: string;
  version: string;
  manifestDigest: string;
  payloadDigest: string;
  status: string;
  permissionRegistration: string;
  revision: string;
  tenantIntent: {
    enabled: boolean;
    revision: string;
    expectedRevision: string;
  } | null;
  capabilityGrantRevision: string;
  previousInstallationId: string | null;
  rollbackProhibited: boolean;
}

export interface GovernedArtifactActivationCommand {
  installationId: string;
  expectedRevision: number;
  observationSeconds: number;
  reason: string;
  idempotencyKey: string;
}

export interface GovernedArtifactActivationReceipt {
  operationId: string;
  checkpointRevision: number;
  installationId: string;
  installationRevision: number;
  predecessorInstallationId?: string | null;
  predecessorRevision?: number | null;
  readinessReceiptIds: string[];
  resumed: boolean;
}

const ARTIFACT_INSTALLATION_INVENTORY = `query TenantArtifactInstallations {
  tenantArtifactInstallations { installationId scopeKind slug version manifestDigest payloadDigest status permissionRegistration revision tenantIntent { enabled revision expectedRevision } capabilityGrantRevision previousInstallationId rollbackProhibited }
}`;

const GOVERNED_ARTIFACT_ACTIVATION = `mutation StartGovernedTenantArtifactTransition($installationId: UUID!, $expectedRevision: Int!, $observationSeconds: Int!, $reason: String!, $idempotencyKey: UUID!) {
  startGovernedTenantArtifactTransition(installationId: $installationId, expectedRevision: $expectedRevision, observationSeconds: $observationSeconds, reason: $reason, idempotencyKey: $idempotencyKey) {
    operationId checkpointRevision installationId installationRevision predecessorInstallationId predecessorRevision readinessReceiptIds resumed
  }
}`;

export async function listTenantArtifactInstallations(
  opts: GqlOpts
): Promise<ArtifactInstallationInventoryItem[]> {
  const result = await graphqlRequest<
    Record<string, never>,
    { tenantArtifactInstallations: ArtifactInstallationInventoryItem[] }
  >(ARTIFACT_INSTALLATION_INVENTORY, {}, opts.token, opts.tenantSlug, {
    tenantId: opts.tenantId,
    expectedSessionId: opts.expectedSessionId
  });
  return result.tenantArtifactInstallations;
}

export async function startGovernedArtifactActivation(
  command: GovernedArtifactActivationCommand,
  opts: GqlOpts
): Promise<GovernedArtifactActivationReceipt> {
  const result = await graphqlRequest<
    GovernedArtifactActivationCommand,
    { startGovernedTenantArtifactTransition: GovernedArtifactActivationReceipt }
  >(GOVERNED_ARTIFACT_ACTIVATION, command, opts.token, opts.tenantSlug, {
    tenantId: opts.tenantId,
    expectedSessionId: opts.expectedSessionId
  });
  return result.startGovernedTenantArtifactTransition;
}

export type ArtifactInventoryAction =
  'activate' | 'enable' | 'disable' | 'deactivate' | 'uninstall' | 'rollback';
type ArtifactInventoryBaseCommand = Omit<
  GovernedArtifactActivationCommand,
  'observationSeconds'
>;
export type ArtifactInventoryCommand =
  | ({ action: 'activate' } & GovernedArtifactActivationCommand)
  | ({
      action: 'enable' | 'disable' | 'deactivate' | 'uninstall';
    } & ArtifactInventoryBaseCommand)
  | ({
      action: 'rollback';
      targetInstallationId: string;
      targetCapabilityGrantRevision: number;
    } & ArtifactInventoryBaseCommand);

type ArtifactIntentReceipt = {
  installationId: string;
  enabled: boolean;
  revision: number;
  expectedRevision: number;
};
type ArtifactRemovalReceipt = {
  installationId: string;
  operationId: string;
  revision: number;
};
export type ArtifactInventoryReceipt =
  | { action: 'activate'; receipt: GovernedArtifactActivationReceipt }
  | { action: 'enable' | 'disable'; receipt: ArtifactIntentReceipt }
  | { action: 'deactivate' | 'uninstall'; receipt: ArtifactRemovalReceipt }
  | { action: 'rollback'; receipt: ArtifactRollback };

const SET_ARTIFACT_INTENT = `mutation SetArtifactTenantEnabled($installationId: UUID!, $enabled: Boolean!, $expectedRevision: Int!, $reason: String!, $idempotencyKey: UUID!) {
  setArtifactTenantEnabled(installationId: $installationId, enabled: $enabled, expectedRevision: $expectedRevision, reason: $reason, idempotencyKey: $idempotencyKey) { installationId enabled revision expectedRevision }
}`;
const DEACTIVATE_ARTIFACT = `mutation DeactivateTenantArtifact($installationId: UUID!, $expectedRevision: Int!, $reason: String!, $idempotencyKey: UUID!) {
  deactivateTenantArtifact(installationId: $installationId, expectedRevision: $expectedRevision, reason: $reason, idempotencyKey: $idempotencyKey) { installationId operationId revision }
}`;
const UNINSTALL_ARTIFACT = `mutation UninstallTenantArtifact($installationId: UUID!, $expectedRevision: Int!, $reason: String!, $idempotencyKey: UUID!) {
  uninstallTenantArtifact(installationId: $installationId, expectedRevision: $expectedRevision, reason: $reason, idempotencyKey: $idempotencyKey) { installationId operationId revision }
}`;

export async function executeArtifactInventoryCommand(
  command: ArtifactInventoryCommand,
  opts: GqlOpts
): Promise<ArtifactInventoryReceipt> {
  const { installationId, expectedRevision, reason, idempotencyKey, action } =
    command;
  const variables = {
    installationId,
    expectedRevision,
    reason,
    idempotencyKey
  };
  const scope = {
    tenantId: opts.tenantId,
    expectedSessionId: opts.expectedSessionId
  };
  switch (command.action) {
    case 'activate':
      return {
        action: 'activate',
        receipt: await startGovernedArtifactActivation(
          { ...variables, observationSeconds: command.observationSeconds },
          opts
        )
      };
    case 'enable':
    case 'disable': {
      const result = await graphqlRequest<
        ArtifactInventoryBaseCommand & { enabled: boolean },
        { setArtifactTenantEnabled: ArtifactIntentReceipt }
      >(
        SET_ARTIFACT_INTENT,
        { ...variables, enabled: action === 'enable' },
        opts.token,
        opts.tenantSlug,
        scope
      );
      return {
        action: command.action,
        receipt: result.setArtifactTenantEnabled
      };
    }
    case 'deactivate': {
      const result = await graphqlRequest<
        ArtifactInventoryBaseCommand,
        { deactivateTenantArtifact: ArtifactRemovalReceipt }
      >(DEACTIVATE_ARTIFACT, variables, opts.token, opts.tenantSlug, scope);
      return {
        action: command.action,
        receipt: result.deactivateTenantArtifact
      };
    }
    case 'uninstall': {
      const result = await graphqlRequest<
        ArtifactInventoryBaseCommand,
        { uninstallTenantArtifact: ArtifactRemovalReceipt }
      >(UNINSTALL_ARTIFACT, variables, opts.token, opts.tenantSlug, scope);
      return {
        action: command.action,
        receipt: result.uninstallTenantArtifact
      };
    }
    case 'rollback':
      return {
        action: 'rollback',
        receipt: await rollbackTenantArtifact(
          installationId,
          expectedRevision,
          reason,
          command.targetCapabilityGrantRevision,
          idempotencyKey,
          opts
        )
      };
  }
}

// Browser projection of rustok_api::module_marketplace admission DTOs.
export interface ArtifactAdmissionSelection {
  slug: string;
  version: string;
}
export interface ArtifactAdmissionDependency extends ArtifactAdmissionSelection {
  manifestDigest: string;
  payloadDigest: string;
}
export interface ArtifactAdmissionPreview extends ArtifactAdmissionDependency {
  confirmationDigest: string;
  dependencies: ArtifactAdmissionDependency[];
  grantedCapabilities: string[];
  trustPolicyRevision: string;
  capabilityPolicyRevision: string;
  capabilityGrantRevision: string;
}
export interface ArtifactAdmissionConfirmation extends ArtifactAdmissionSelection {
  confirmationDigest: string;
  idempotencyKey: string;
}
export interface ArtifactAdmissionReceipt {
  installationId: string;
  created: boolean;
  permissionRegistration: 'not_required' | 'pending' | 'registered';
}

async function artifactAdmissionRequest<T>(
  path: '' | '/preview',
  body: ArtifactAdmissionSelection | ArtifactAdmissionConfirmation,
  opts: GqlOpts
): Promise<T> {
  const { expectedSessionId, tenantSlug, tenantId } = opts;
  if (!expectedSessionId || !tenantSlug || !tenantId) {
    throw new Error('Sign in to review artifact admission.');
  }
  const response = await fetch('/api/rustok/artifact-admission' + path, {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      'X-Tenant-Slug': tenantSlug,
      'X-Tenant-ID': tenantId,
      [RUSTOK_EXPECTED_SESSION_ID_HEADER]: expectedSessionId
    },
    body: JSON.stringify(body),
    cache: 'no-store',
    credentials: 'same-origin',
    redirect: 'error'
  });
  if (!response.ok) {
    notifyAdminSessionState(response, expectedSessionId);
    throw await readHttpError(
      response,
      `Artifact admission request failed with status ${response.status}`
    );
  }
  return response.json() as Promise<T>;
}

export async function previewArtifactAdmission(
  selection: ArtifactAdmissionSelection,
  opts: GqlOpts
): Promise<ArtifactAdmissionPreview> {
  return artifactAdmissionRequest(
    '/preview',
    {
      slug: selection.slug,
      version: selection.version
    },
    opts
  );
}

export async function confirmArtifactAdmission(
  confirmation: ArtifactAdmissionConfirmation,
  opts: GqlOpts
): Promise<ArtifactAdmissionReceipt> {
  return artifactAdmissionRequest(
    '',
    {
      slug: confirmation.slug,
      version: confirmation.version,
      confirmationDigest: confirmation.confirmationDigest,
      idempotencyKey: confirmation.idempotencyKey
    },
    opts
  );
}

// ---------------------------------------------------------------------------
// Marketplace Registry Governance REST Transport Client
// ---------------------------------------------------------------------------

async function governanceRestRequest<B, T>(
  method: string,
  path: string,
  body?: B,
  opts: GqlOpts = {},
  idempotencyKey?: string
): Promise<T> {
  const { expectedSessionId, tenantSlug, tenantId } = opts;
  if (!expectedSessionId || !tenantSlug || !tenantId) {
    throw new Error('Sign in to manage registry operations.');
  }
  const url = '/api/rustok/registry/' + path;
  const headers: Record<string, string> = {
    'Content-Type': 'application/json',
    'X-Tenant-Slug': tenantSlug,
    'X-Tenant-ID': tenantId,
    [RUSTOK_EXPECTED_SESSION_ID_HEADER]: expectedSessionId
  };
  if (method !== 'GET') {
    headers['Idempotency-Key'] = idempotencyKey ?? crypto.randomUUID();
  }

  const response = await fetch(url, {
    method,
    headers,
    body: body !== undefined ? JSON.stringify(body) : undefined,
    cache: 'no-store',
    credentials: 'same-origin',
    redirect: 'error'
  });

  if (!response.ok) {
    notifyAdminSessionState(response, expectedSessionId);
    throw await readHttpError(
      response,
      `Registry request failed with status ${response.status}`
    );
  }

  return response.json() as Promise<T>;
}

export async function fetchRegistryPublishRequestStatus(
  requestId: string,
  opts: GqlOpts = {}
): Promise<RegistryPublishStatusContract> {
  return governanceRestRequest<undefined, RegistryPublishStatusContract>(
    'GET',
    `publish/${encodeURIComponent(requestId)}`,
    undefined,
    opts
  );
}

export async function validateRegistryPublishRequest(
  requestId: string,
  expectedRequestRevision: number,
  retryRejected: boolean,
  dryRun = false,
  opts: GqlOpts = {},
  idempotencyKey?: string
): Promise<RegistryMutationResult> {
  return governanceRestRequest(
    'POST',
    `publish/${encodeURIComponent(requestId)}/validate`,
    {
      schema_version: 1,
      dry_run: dryRun,
      expectedRequestRevision,
      retryRejected
    },
    opts,
    idempotencyKey
  );
}

export async function approveRegistryPublishRequest(
  requestId: string,
  expectedRequestRevision: number,
  expectedPublisherId: string,
  reason?: string,
  reasonCode?: string,
  dryRun = false,
  opts: GqlOpts = {},
  idempotencyKey?: string
): Promise<RegistryMutationResult> {
  return governanceRestRequest(
    'POST',
    `publish/${encodeURIComponent(requestId)}/approve`,
    {
      schema_version: 1,
      dry_run: dryRun,
      expectedRequestRevision,
      expectedPublisherId,
      reason: reason || undefined,
      reason_code: reasonCode || undefined
    },
    opts,
    idempotencyKey
  );
}

export async function rejectRegistryPublishRequest(
  requestId: string,
  expectedRequestRevision: number,
  reason: string,
  reasonCode: string,
  dryRun = false,
  opts: GqlOpts = {},
  idempotencyKey?: string
): Promise<RegistryMutationResult> {
  return governanceRestRequest(
    'POST',
    `publish/${encodeURIComponent(requestId)}/reject`,
    {
      schema_version: 1,
      dry_run: dryRun,
      expectedRequestRevision,
      reason,
      reason_code: reasonCode
    },
    opts,
    idempotencyKey
  );
}

export async function requestChangesRegistryPublishRequest(
  requestId: string,
  expectedRequestRevision: number,
  reason: string,
  reasonCode: string,
  dryRun = false,
  opts: GqlOpts = {},
  idempotencyKey?: string
): Promise<RegistryMutationResult> {
  return governanceRestRequest(
    'POST',
    `publish/${encodeURIComponent(requestId)}/request-changes`,
    {
      schema_version: 1,
      dry_run: dryRun,
      expectedRequestRevision,
      reason,
      reason_code: reasonCode
    },
    opts,
    idempotencyKey
  );
}

export async function holdRegistryPublishRequest(
  requestId: string,
  expectedRequestRevision: number,
  reason: string,
  reasonCode: string,
  dryRun = false,
  opts: GqlOpts = {},
  idempotencyKey?: string
): Promise<RegistryMutationResult> {
  return governanceRestRequest(
    'POST',
    `publish/${encodeURIComponent(requestId)}/hold`,
    {
      schema_version: 1,
      dry_run: dryRun,
      expectedRequestRevision,
      reason,
      reason_code: reasonCode
    },
    opts,
    idempotencyKey
  );
}

export async function resumeRegistryPublishRequest(
  requestId: string,
  expectedRequestRevision: number,
  reason: string,
  reasonCode: string,
  dryRun = false,
  opts: GqlOpts = {},
  idempotencyKey?: string
): Promise<RegistryMutationResult> {
  return governanceRestRequest(
    'POST',
    `publish/${encodeURIComponent(requestId)}/resume`,
    {
      schema_version: 1,
      dry_run: dryRun,
      expectedRequestRevision,
      reason,
      reason_code: reasonCode
    },
    opts,
    idempotencyKey
  );
}

export async function transferRegistryOwner(
  slug: string,
  expectedRevision: number,
  newOwnerUserId: string,
  reason: string,
  reasonCode: string,
  dryRun = false,
  opts: GqlOpts = {},
  idempotencyKey?: string
): Promise<RegistryMutationResult> {
  return governanceRestRequest(
    'POST',
    'owner-transfer',
    {
      schema_version: 1,
      dry_run: dryRun,
      expectedRevision,
      slug,
      new_owner_user_id: newOwnerUserId,
      reason,
      reason_code: reasonCode
    },
    opts,
    idempotencyKey
  );
}

export async function yankRegistryRelease(
  slug: string,
  expectedRevision: number,
  version: string,
  reason: string,
  reasonCode: string,
  dryRun = false,
  opts: GqlOpts = {},
  idempotencyKey?: string
): Promise<RegistryMutationResult> {
  return governanceRestRequest(
    'POST',
    'yank',
    {
      schema_version: 1,
      dry_run: dryRun,
      expectedRevision,
      slug,
      version,
      reason,
      reason_code: reasonCode
    },
    opts,
    idempotencyKey
  );
}

export async function unyankRegistryRelease(
  slug: string,
  expectedRevision: number,
  version: string,
  reason: string,
  reasonCode: string,
  dryRun = false,
  opts: GqlOpts = {},
  idempotencyKey?: string
): Promise<RegistryMutationResult> {
  return governanceRestRequest(
    'POST',
    'unyank',
    {
      schema_version: 1,
      dry_run: dryRun,
      expectedRevision,
      slug,
      version,
      reason,
      reason_code: reasonCode
    },
    opts,
    idempotencyKey
  );
}
