'use client';

import {
  IconBolt,
  IconLayoutGrid,
  IconPackage,
  IconRefresh,
  IconShieldLock,
  IconShoppingBag,
  IconTable
} from '@tabler/icons-react';
import { usePathname, useRouter, useSearchParams } from 'next/navigation';
import { useTranslations } from '@rustok/next-fluent/client';
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState
} from 'react';
import { toast } from '@/shared/ui/toast/store';
import {
  admitsModuleCommand,
  isModuleRefreshCurrent,
  marketplaceDetailForScope,
  moduleOrchestrationAvailability,
  moduleOrchestrationErrors,
  readModuleOrchestration,
  reconcileModuleRegistry,
  requireAcknowledgedModuleRevisions
} from './module-refresh';

import { Badge } from '@/shared/ui/shadcn/badge';
import { Button } from '@/shared/ui/shadcn/button';
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle
} from '@/shared/ui/shadcn/card';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle
} from '@/shared/ui/shadcn/dialog';
import { Input } from '@/shared/ui/shadcn/input';
import { Progress } from '@/shared/ui/shadcn/progress';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue
} from '@/shared/ui/shadcn/select';
import { Switch } from '@/shared/ui/shadcn/switch';
import {
  Tabs,
  TabsContent,
  TabsList,
  TabsTrigger
} from '@/shared/ui/shadcn/tabs';
import {
  DataTableEmptyState,
  DataTableStatic
} from '@/widgets/data-table/data-table-static';
import type { DataTableStaticColumn } from '@/widgets/data-table/data-table-static';

import {
  finalizeModuleTransition,
  rollbackModuleTransition,
  getActiveBuild,
  getBuildHistory,
  getMarketplaceModule,
  getTransitionCheckpoint,
  getModuleDependencyPreview,
  getModuleCompositionSnapshot,
  type ModuleDependencyPreview,
  installModule,
  listActiveModuleTransitions,
  listInstalledModules,
  listMarketplaceModules,
  listMarketplaceRegistryFreshness,
  listModules,
  listRetentionHolds,
  getTenantModuleSettings,
  type ModuleSettingField,
  type BuildJob,
  type GqlOpts,
  type InstalledModule,
  type MarketplaceModule,
  type MarketplaceRegistryFreshness,
  type ModuleInfo,
  type ModuleTransitionCheckpoint,
  type RetentionHold,
  toggleModule,
  uninstallModule,
  upgradeModule
} from '@/shared/api/modules';
import { ModuleDetailPanel } from './module-detail-panel';
import { ModuleCard } from './module-card';
import { ArtifactAdmissionPanel } from './artifact-admission-panel';
import { ArtifactInventoryPanel } from './artifact-inventory-panel';
import { ModuleUpdateCard } from './module-update-card';
import {
  TransitionControlCard,
  type TransitionAction
} from './transition-control-card';
import { RecoveryWorkspace } from './recovery-workspace';
import {
  createWorkspaceCommandGate,
  type WorkspaceCommand,
  type WorkspaceWriteLease,
  type PendingRecoveryCommand
} from './workspace-command';
import { ModuleSettingsDialog } from './module-settings-dialog';
import { useEnabledModulesContext } from '@/shared/lib/enabled-modules-context';
import { ForumModuleSettingsFields } from './module-settings-fields/forum';
import { BlogModuleSettingsFields } from './module-settings-fields/blog';
import {
  CommerceShopRoutesFields,
  SHOP_URLS_SETTING
} from './module-settings-fields/shop-routes';
import {
  fetchSiteLanguageSelection,
  type EnabledSiteLanguage
} from '@/shared/api/site-languages-api';

interface ModulesListProps {
  apiOpts: GqlOpts;
  adminSurface: 'leptos-admin' | 'next-admin';
  modules: ModuleInfo[];
  marketplaceModules: MarketplaceModule[];
  marketplaceRegistryFreshness: MarketplaceRegistryFreshness[];
  installedModules: InstalledModule[];
  activeBuild: BuildJob | null;
  tenantStateKnown: boolean;
  activeBuildKnown: boolean;
  buildHistoryKnown: boolean;
  buildHistory: BuildJob[];
  loadErrors?: string[];
  orchestrationErrors?: string[];
}

interface CatalogFilters {
  search: string;
  category: string;
  source: string;
  trustLevel: string;
  onlyCompatible: boolean;
  installedOnly: boolean;
}

const DEFAULT_FILTERS: CatalogFilters = {
  search: '',
  category: 'all',
  source: 'all',
  trustLevel: 'all',
  onlyCompatible: false,
  installedOnly: false
};

function upsertBuildJob(builds: BuildJob[], nextBuild: BuildJob): BuildJob[] {
  return [
    nextBuild,
    ...builds.filter((build) => build.id !== nextBuild.id)
  ].slice(0, 10);
}

function humanizeLabel(value: string): string {
  return value
    .toLowerCase()
    .split('_')
    .map((part) => part.charAt(0).toUpperCase() + part.slice(1))
    .join(' ');
}

function formatBuildSummary(build: BuildJob): string {
  return `${humanizeLabel(build.status)} / ${humanizeLabel(build.stage)} / ${build.progress}%`;
}

function formatRegistryLastSuccess(unixMs?: number | null): string {
  if (unixMs === null || unixMs === undefined) {
    return 'Never';
  }
  const value = new Date(unixMs);
  return Number.isNaN(value.getTime()) ? 'Never' : value.toISOString();
}

function registryStatusVariant(
  status: MarketplaceRegistryFreshness['status']
): 'default' | 'secondary' | 'destructive' {
  if (status === 'READY') return 'default';
  if (status === 'DEGRADED') return 'destructive';
  return 'secondary';
}

function formatTimestamp(value?: string | null): string {
  if (!value) {
    return 'Not available';
  }

  const timestamp = new Date(value);
  if (Number.isNaN(timestamp.getTime())) {
    return value;
  }

  return new Intl.DateTimeFormat(undefined, {
    dateStyle: 'medium',
    timeStyle: 'short'
  }).format(timestamp);
}

function catalogEntryToModuleInfo(module: MarketplaceModule): ModuleInfo {
  return {
    moduleSlug: module.slug,
    name: module.name,
    description: module.description,
    version: module.latestVersion,
    kind: module.kind,
    dependencies: module.dependencies,
    enabled: false,
    lifecycleRevision: 0,
    ownership: module.ownership,
    trustLevel: module.trustLevel,
    recommendedAdminSurfaces: module.recommendedAdminSurfaces,
    showcaseAdminSurfaces: module.showcaseAdminSurfaces
  };
}

function isBuildActive(build: BuildJob | null): boolean {
  if (!build) {
    return false;
  }

  return build.status === 'QUEUED' || build.status === 'RUNNING';
}

function normalizeCatalogFilters(filters: CatalogFilters): {
  search?: string;
  category?: string;
  source?: string;
  trustLevel?: string;
  onlyCompatible?: boolean;
  installedOnly?: boolean;
} {
  return {
    search: filters.search.trim() || undefined,
    category: filters.category !== 'all' ? filters.category : undefined,
    source: filters.source !== 'all' ? filters.source : undefined,
    trustLevel: filters.trustLevel !== 'all' ? filters.trustLevel : undefined,
    onlyCompatible: filters.onlyCompatible || undefined,
    installedOnly: filters.installedOnly || undefined
  };
}

type CompositionChange =
  | { action: 'INSTALL'; slug: string; version: string }
  | { action: 'UNINSTALL'; slug: string };

type PendingCompositionPreview = {
  request: number;
  change: CompositionChange;
  scope: GqlOpts;
  plan?: ModuleDependencyPreview;
  error?: string;
};

function hasDependencyBlockers(plan: ModuleDependencyPreview): boolean {
  return plan.blockingDependents.length > 0 || plan.blockedReason !== null;
}

export function ModulesList({
  apiOpts,
  adminSurface,
  modules: initialModules,
  marketplaceModules: initialMarketplaceModules,
  marketplaceRegistryFreshness: initialMarketplaceRegistryFreshness,
  installedModules: initialInstalledModules,
  activeBuild: initialActiveBuild,
  tenantStateKnown: initialTenantStateKnown,
  activeBuildKnown: initialActiveBuildKnown,
  buildHistoryKnown: initialBuildHistoryKnown,
  buildHistory: initialBuildHistory,
  loadErrors = [],
  orchestrationErrors: initialOrchestrationErrors = []
}: ModulesListProps) {
  const { enabledModules } = useEnabledModulesContext();
  const [modules, setModules] = useState(initialModules);
  const [marketplaceCatalog, setMarketplaceCatalog] = useState(
    initialMarketplaceModules
  );
  const [registryFreshness, setRegistryFreshness] = useState(
    initialMarketplaceRegistryFreshness
  );
  const [installedModules, setInstalledModules] = useState(
    initialInstalledModules
  );
  const [activeBuild, setActiveBuild] = useState(initialActiveBuild);
  const [tenantStateKnown, setTenantStateKnown] = useState(
    initialTenantStateKnown
  );
  const [activeBuildKnown, setActiveBuildKnown] = useState(
    initialActiveBuildKnown
  );
  const platformStateKnown = tenantStateKnown && activeBuildKnown;
  const platformObservation = useRef({
    tenantKnown: initialTenantStateKnown,
    buildKnown: initialActiveBuildKnown,
    active: initialActiveBuild !== null
  });
  const publishActiveBuild = useCallback((build: BuildJob | null) => {
    platformObservation.current.buildKnown = true;
    platformObservation.current.active = build !== null;
    setActiveBuild(build);
    setActiveBuildKnown(true);
  }, []);
  const invalidateBuildObservation = useCallback(() => {
    platformObservation.current.buildKnown = false;
    platformObservation.current.active = false;
    setActiveBuild(null);
    setActiveBuildKnown(false);
  }, []);
  const publishTenantObservation = useCallback((known: boolean) => {
    platformObservation.current.tenantKnown = known;
    setTenantStateKnown(known);
  }, []);
  const [buildHistory, setBuildHistory] = useState(initialBuildHistory);
  const [buildHistoryKnown, setBuildHistoryKnown] = useState(
    initialBuildHistoryKnown
  );
  const [orchestrationErrors, setOrchestrationErrors] = useState(
    initialOrchestrationErrors
  );
  const [selectedModuleSlug, setSelectedModuleSlug] = useState<string | null>(
    null
  );
  const [selectedModuleDetail, setSelectedModuleDetail] =
    useState<MarketplaceModule | null>(null);
  const [moduleDetailLoading, setModuleDetailLoading] = useState(false);
  const [moduleDetailConfirmed, setModuleDetailConfirmed] = useState(false);
  const [moduleDetailScope, setModuleDetailScope] = useState<GqlOpts | null>(
    null
  );
  const detailRequest = useRef(0);
  const detailSelection = useRef<string | null>(null);
  const detailObservation = useRef<{
    scope: GqlOpts;
    module: MarketplaceModule;
  } | null>(null);
  const [activeTransitions, setActiveTransitions] = useState<
    ModuleTransitionCheckpoint[]
  >([]);
  const [transitionError, setTransitionError] = useState<string | null>(null);
  const [transitionReading, setTransitionReading] = useState(false);
  const [transitionActionError, setTransitionActionError] = useState<
    string | null
  >(null);
  const transitionRequest = useRef(0);
  const transitionReadPending = useRef(false);
  const transitionObservation = useRef<{
    scope: GqlOpts;
    selection: string | null;
    items: ModuleTransitionCheckpoint[];
  } | null>(null);
  const transitionSelection = useRef<string | null>(null);
  const transitionKeys = useRef(new Map<string, string>());
  const lifecycleKeys = useRef(new Map<string, string>());
  const acknowledgedLifecycleRevisions = useRef(new Map<string, number>());
  const [transitionScope, setTransitionScope] = useState<GqlOpts | null>(null);
  const [retentionHolds, setRetentionHolds] = useState<RetentionHold[]>([]);
  const [retentionScope, setRetentionScope] = useState<GqlOpts | null>(null);
  const [retentionError, setRetentionError] = useState<string | null>(null);
  const settingsRequest = useRef(0);
  const orchestrationRequest = useRef(0);
  const orchestrationPending = useRef(false);
  const buildRefreshRequest = useRef(0);
  const catalogRequest = useRef(0);
  const catalogPending = useRef(false);
  const [settingsDialog, setSettingsDialog] = useState<{
    open: boolean;
    slug: string;
    settings: string;
    settingsSchema: ModuleSettingField[];
    siteLanguages?: EnabledSiteLanguage[];
    revision: number;
    scope: GqlOpts | null;
    request: number;
  }>({
    open: false,
    slug: '',
    settings: '{}',
    settingsSchema: [],
    revision: 0,
    scope: null,
    request: 0
  });
  const [catalogFilterDraft, setCatalogFilterDraft] = useState(DEFAULT_FILTERS);
  const [appliedCatalogFilters, setAppliedCatalogFilters] =
    useState(DEFAULT_FILTERS);
  const appliedCatalogFiltersRef = useRef(DEFAULT_FILTERS);
  const [catalogRefreshing, setCatalogRefreshing] = useState(false);
  const [knownCategories, setKnownCategories] = useState(
    Array.from(
      new Set(
        initialMarketplaceModules
          .map((module) => module.category)
          .filter((category) => category.length > 0)
      )
    ).sort((left, right) => left.localeCompare(right))
  );
  const [knownSources, setKnownSources] = useState(
    Array.from(
      new Set(
        initialMarketplaceModules.map((module) => module.source).filter(Boolean)
      )
    ).sort((left, right) => left.localeCompare(right))
  );
  const [loading, setLoading] = useState<string | null>(null);
  const [platformLoading, setPlatformLoading] = useState<string | null>(null);
  const [installedViewMode, setInstalledViewMode] = useState<'grid' | 'table'>(
    'grid'
  );
  const [moduleSort, setModuleSort] = useState<{
    columnId: string;
    direction: 'asc' | 'desc';
  } | null>({ columnId: 'module', direction: 'asc' });
  const router = useRouter();
  const pathname = usePathname();
  const searchParams = useSearchParams();
  const t = useTranslations('modules');
  const [compositionPreview, setCompositionPreview] =
    useState<PendingCompositionPreview | null>(null);
  const compositionPreviewRequest = useRef(0);
  const activeScope = useRef<GqlOpts | null>(null);
  const commandGate = useRef(createWorkspaceCommandGate<GqlOpts>());
  const [workspaceBusy, setWorkspaceBusy] = useState(false);
  const [artifactInventoryEpoch, setArtifactInventoryEpoch] = useState(0);
  const recoveryCommands = useRef(new Map<string, PendingRecoveryCommand>());

  const beginCommand = useCallback((scope: GqlOpts) => {
    const lease = commandGate.current.acquire(scope, activeScope.current);
    if (!lease) return null;
    setWorkspaceBusy(true);
    buildRefreshRequest.current += 1;
    // Any module write can change the selected transition. Cancel publication
    // from an earlier read, including one already waiting for the network.
    transitionRequest.current += 1;
    transitionReadPending.current = false;
    transitionObservation.current = null;
    setTransitionReading(false);
    setTransitionScope(null);
    return lease;
  }, []);

  const releaseCommand = useCallback((lease: WorkspaceCommand<GqlOpts>) => {
    if (!commandGate.current.release(lease)) return;
    setWorkspaceBusy(false);
    setLoading(null);
    setPlatformLoading(null);
  }, []);
  useLayoutEffect(() => {
    activeScope.current = apiOpts;
    setWorkspaceBusy(false);
    setLoading(null);
    setPlatformLoading(null);
    setTransitionActionError(null);
    return () => {
      activeScope.current = null;
      commandGate.current.reset();
      recoveryCommands.current.clear();
      transitionRequest.current += 1;
      transitionReadPending.current = false;
      transitionObservation.current = null;
      transitionKeys.current.clear();
      lifecycleKeys.current.clear();
      acknowledgedLifecycleRevisions.current.clear();
      buildRefreshRequest.current += 1;
      catalogRequest.current += 1;
      orchestrationPending.current = false;
      catalogPending.current = false;
    };
  }, [apiOpts]);
  useEffect(() => {
    return () => {
      settingsRequest.current += 1;
      orchestrationRequest.current += 1;
      compositionPreviewRequest.current += 1;
    };
  }, [apiOpts]);
  const openSettings = useCallback(
    async (slug: string) => {
      const request = ++settingsRequest.current;
      try {
        const current = await getTenantModuleSettings(slug, apiOpts);
        if (
          request !== settingsRequest.current ||
          activeScope.current !== apiOpts
        )
          return;
        const siteLanguages =
          slug === 'commerce' &&
          current.settingsSchema.some(({ key }) => key === SHOP_URLS_SETTING)
            ? (await fetchSiteLanguageSelection(apiOpts)).enabledLanguages
            : undefined;
        setSettingsDialog((prev) =>
          activeScope.current !== apiOpts || request !== settingsRequest.current
            ? prev
            : {
                open: true,
                slug,
                settings: current.settings,
                settingsSchema: current.settingsSchema,
                siteLanguages,
                revision: current.revision,
                scope: apiOpts,
                request
              }
        );
      } catch (error) {
        if (
          request === settingsRequest.current &&
          activeScope.current === apiOpts
        ) {
          toast.error(
            error instanceof Error
              ? error.message
              : 'Failed to load module settings'
          );
        }
      }
    },
    [apiOpts]
  );

  const installedSet = new Set(installedModules.map((module) => module.slug));
  const installedMap = new Map(
    installedModules.map((module) => [module.slug, module])
  );
  const coreModules = modules.filter(
    (module) =>
      installedMap.get(module.moduleSlug)?.required ?? module.kind === 'core'
  );
  const optionalModules = modules.filter(
    (module) =>
      !(installedMap.get(module.moduleSlug)?.required ?? module.kind === 'core')
  );
  const catalogMap = new Map(
    marketplaceCatalog.map((module) => [module.slug, module])
  );
  const installedOptionalModules = optionalModules.filter((module) =>
    installedSet.has(module.moduleSlug)
  );
  const marketplaceModules = marketplaceCatalog.filter(
    (module) => !installedSet.has(module.slug)
  );
  const updateCandidates = marketplaceCatalog
    .map((module) => ({
      module,
      installedModule: installedMap.get(module.slug)
    }))
    .filter(
      (
        entry
      ): entry is {
        module: MarketplaceModule;
        installedModule: InstalledModule;
      } =>
        Boolean(
          entry.installedModule?.version &&
          entry.installedModule.version !== entry.module.latestVersion
        )
    );
  const visibleInstalledCount =
    coreModules.length + installedOptionalModules.length;
  const latestBuild = activeBuild ?? buildHistory[0] ?? null;
  const isShowcaseSurface = adminSurface === 'next-admin';

  useEffect(() => {
    const moduleFromUrl = searchParams.get('module');
    if (moduleFromUrl !== selectedModuleSlug) {
      setSelectedModuleSlug(moduleFromUrl);
      if (!moduleFromUrl) {
        setSelectedModuleDetail(null);
        setModuleDetailLoading(false);
      }
    }
  }, [searchParams, selectedModuleSlug]);

  useLayoutEffect(() => {
    detailSelection.current = selectedModuleSlug;
    detailObservation.current = null;
    detailRequest.current += 1;
    setModuleDetailConfirmed(false);
    if (!selectedModuleSlug) setModuleDetailLoading(false);
    return () => {
      detailSelection.current = null;
      detailObservation.current = null;
      detailRequest.current += 1;
    };
  }, [apiOpts, selectedModuleSlug]);

  const refreshModuleDetail = useCallback(
    async (slug: string) => {
      if (activeScope.current !== apiOpts || detailSelection.current !== slug)
        return;
      const request = ++detailRequest.current;
      detailObservation.current = null;
      setModuleDetailConfirmed(false);
      setModuleDetailLoading(true);
      const current = () =>
        isModuleRefreshCurrent(
          apiOpts,
          activeScope.current,
          request,
          detailRequest.current
        ) && detailSelection.current === slug;
      try {
        const detail = await getMarketplaceModule(slug, apiOpts);
        if (!current()) return;
        if (!detail || detail.slug !== slug) {
          setSelectedModuleDetail(null);
          return;
        }
        detailObservation.current = { scope: apiOpts, module: detail };
        setSelectedModuleDetail(detail);
        setModuleDetailScope(apiOpts);
        setModuleDetailConfirmed(true);
      } catch (err) {
        if (current()) {
          setSelectedModuleDetail(null);
          toast.error(
            err instanceof Error ? err.message : 'Failed to load module detail'
          );
        }
      } finally {
        if (current()) setModuleDetailLoading(false);
      }
    },
    [apiOpts]
  );

  useEffect(() => {
    if (selectedModuleSlug) void refreshModuleDetail(selectedModuleSlug);
  }, [refreshModuleDetail, selectedModuleSlug]);

  const opIdFromUrl =
    searchParams.get('op_id') ?? searchParams.get('operation_id');
  useLayoutEffect(() => {
    transitionSelection.current = opIdFromUrl;
    transitionObservation.current = null;
    transitionRequest.current += 1;
    transitionReadPending.current = false;
    setTransitionScope(null);
    setRetentionScope(null);
    setTransitionReading(false);
  }, [apiOpts, opIdFromUrl]);

  const refreshTransitions = useCallback(
    async (afterCommand = false) => {
      if (
        activeScope.current !== apiOpts ||
        transitionReadPending.current ||
        (!afterCommand && commandGate.current.isBusy())
      )
        return;
      const selection = transitionSelection.current;
      const request = ++transitionRequest.current;
      transitionReadPending.current = true;
      setTransitionReading(true);
      const current = () =>
        isModuleRefreshCurrent(
          apiOpts,
          activeScope.current,
          request,
          transitionRequest.current
        ) && selection === transitionSelection.current;
      try {
        const [active, selected, holds] = await Promise.allSettled([
          listActiveModuleTransitions(apiOpts),
          selection
            ? getTransitionCheckpoint(selection, apiOpts)
            : Promise.resolve(null),
          listRetentionHolds(apiOpts)
        ]);
        if (!current()) return;
        if (active.status === 'fulfilled') {
          let items = active.value;
          let error: string | null = null;
          if (selection) {
            if (
              selected.status === 'fulfilled' &&
              selected.value?.operationId === selection
            ) {
              const chosen = selected.value;
              const newer = items.find(
                (item) =>
                  item.operationId === selection &&
                  item.revision >= chosen.revision
              );
              items = [
                newer ?? chosen,
                ...items.filter((item) => item.operationId !== selection)
              ];
            } else {
              error =
                selected.status === 'rejected' &&
                selected.reason instanceof Error
                  ? selected.reason.message
                  : 'The selected transition was not found or did not match.';
            }
          }
          setActiveTransitions(items);
          setTransitionError(error);
          transitionObservation.current = error
            ? null
            : { scope: apiOpts, selection, items };
        } else {
          transitionObservation.current = null;
          setActiveTransitions([]);
          setTransitionError(
            active.reason instanceof Error
              ? active.reason.message
              : 'Failed to load module transitions'
          );
        }
        setTransitionScope(apiOpts);
        if (holds.status === 'fulfilled') {
          setRetentionHolds(holds.value);
          setRetentionError(null);
        } else {
          setRetentionHolds([]);
          setRetentionError(
            holds.reason instanceof Error
              ? holds.reason.message
              : 'Failed to load retention holds'
          );
        }
        setRetentionScope(apiOpts);
      } finally {
        if (current()) {
          transitionReadPending.current = false;
          setTransitionReading(false);
        }
      }
    },
    [apiOpts]
  );

  useEffect(() => {
    void refreshTransitions();
    const interval = window.setInterval(() => {
      void refreshTransitions();
    }, 5000);
    return () => window.clearInterval(interval);
  }, [refreshTransitions, opIdFromUrl]);

  const refreshMarketplaceCatalog = useCallback(
    async (nextFilters: CatalogFilters, silent = false) => {
      if (
        activeScope.current !== apiOpts ||
        appliedCatalogFiltersRef.current !== nextFilters
      )
        return;
      const request = ++catalogRequest.current;
      catalogPending.current = true;
      if (!silent) setCatalogRefreshing(true);
      const isCurrent = () =>
        isModuleRefreshCurrent(
          apiOpts,
          activeScope.current,
          request,
          catalogRequest.current
        ) && appliedCatalogFiltersRef.current === nextFilters;

      try {
        const normalized = normalizeCatalogFilters(nextFilters);
        const modules = await listMarketplaceModules(
          normalized.search,
          normalized.category,
          normalized.source,
          normalized.trustLevel,
          normalized.onlyCompatible,
          normalized.installedOnly,
          apiOpts
        );
        if (!isCurrent()) return;
        setMarketplaceCatalog(modules);
        setKnownCategories((prev) =>
          Array.from(
            new Set([
              ...prev,
              ...modules
                .map((module) => module.category)
                .filter((category) => category.length > 0)
            ])
          ).sort((left, right) => left.localeCompare(right))
        );
        setKnownSources((prev) =>
          Array.from(
            new Set([
              ...prev,
              ...modules.map((module) => module.source).filter(Boolean)
            ])
          ).sort((left, right) => left.localeCompare(right))
        );
        try {
          const freshness = await listMarketplaceRegistryFreshness(apiOpts);
          if (isCurrent()) setRegistryFreshness(freshness);
        } catch {
          // Read-only module users may lack registry-observation permission.
        }
      } catch (error) {
        if (isCurrent() && !silent) throw error;
      } finally {
        if (isCurrent()) {
          catalogPending.current = false;
          setCatalogRefreshing(false);
        }
      }
    },
    [apiOpts]
  );

  const refreshOrchestrationState = useCallback(
    async (polling = false) => {
      if (
        activeScope.current !== apiOpts ||
        (polling &&
          (orchestrationPending.current || commandGate.current.isBusy()))
      )
        return;
      const request = ++orchestrationRequest.current;
      const buildRequest = ++buildRefreshRequest.current;
      orchestrationPending.current = true;
      const catalogRefresh =
        !polling || !catalogPending.current
          ? refreshMarketplaceCatalog(appliedCatalogFiltersRef.current, true)
          : undefined;
      const isCurrent = () =>
        isModuleRefreshCurrent(
          apiOpts,
          activeScope.current,
          request,
          orchestrationRequest.current
        );
      try {
        const observation = await readModuleOrchestration(
          () => getActiveBuild(apiOpts),
          () => getBuildHistory(10, 0, apiOpts),
          () => listModules(apiOpts),
          () => listInstalledModules(apiOpts)
        );
        if (!isCurrent() || buildRequest !== buildRefreshRequest.current)
          return;

        const { build, history } = observation;
        let composition = observation.modules;
        if (composition.status === 'fulfilled') {
          try {
            requireAcknowledgedModuleRevisions(
              composition.value[0].modules,
              composition.value[1],
              acknowledgedLifecycleRevisions.current
            );
          } catch (reason) {
            composition = { status: 'rejected', reason };
          }
        }
        if (composition.status === 'fulfilled') {
          const [registry, installed] = composition.value;
          setModules((previous) =>
            reconcileModuleRegistry(previous, registry.modules)
          );
          setInstalledModules(installed);
          // Keep the acknowledged floor until scope replacement; a later
          // stale replica response must never regress a confirmed write.
        }
        // Tenant writes depend on the tenant registry and its acknowledged
        // revisions, never on a host-global build read. Platform commands
        // require both observations; a failed build read is not an empty build.
        const availability = moduleOrchestrationAvailability({
          build,
          history,
          modules: composition
        });
        publishTenantObservation(availability.tenantStateKnown);
        if (build.status === 'fulfilled') publishActiveBuild(build.value);
        else invalidateBuildObservation();
        setBuildHistory(history.status === 'fulfilled' ? history.value : []);
        setBuildHistoryKnown(availability.buildHistoryKnown);

        setOrchestrationErrors(
          moduleOrchestrationErrors({ build, history, modules: composition })
        );
      } finally {
        await catalogRefresh;
        if (isCurrent()) orchestrationPending.current = false;
      }
    },
    [
      apiOpts,
      refreshMarketplaceCatalog,
      publishActiveBuild,
      invalidateBuildObservation,
      publishTenantObservation
    ]
  );

  const reconcileCommand = useCallback(
    async (lease: WorkspaceCommand<GqlOpts>) => {
      if (!commandGate.current.owns(lease, activeScope.current)) return;
      // A lost response is not proof of rollback. Do not release controls
      // until both owner reads settle, even when the child dialog unmounts.
      publishTenantObservation(false);
      try {
        await refreshOrchestrationState();
        if (!commandGate.current.owns(lease, activeScope.current)) return;
        await refreshTransitions(true);
        if (!commandGate.current.owns(lease, activeScope.current)) return;
        const selectedSlug = detailSelection.current;
        if (selectedSlug) await refreshModuleDetail(selectedSlug);
        if (commandGate.current.owns(lease, activeScope.current))
          router.refresh();
      } catch (error) {
        if (commandGate.current.owns(lease, activeScope.current)) {
          publishTenantObservation(false);
          invalidateBuildObservation();
          setOrchestrationErrors([
            error instanceof Error ? error.message : 'Reconciliation failed'
          ]);
        }
      } finally {
        releaseCommand(lease);
      }
    },
    [
      publishTenantObservation,
      refreshOrchestrationState,
      refreshTransitions,
      refreshModuleDetail,
      router,
      invalidateBuildObservation,
      releaseCommand
    ]
  );

  // Admission does not require a static composition or an idle build. It
  // still holds the workspace's exclusive write lease through reconciliation.
  const beginAdmissionWrite = useCallback(() => {
    const lease = beginCommand(apiOpts);
    return lease
      ? async () => {
          await reconcileCommand(lease);
          if (activeScope.current === apiOpts)
            setArtifactInventoryEpoch((value) => value + 1);
        }
      : null;
  }, [apiOpts, beginCommand, reconcileCommand]);

  const beginChildWrite = useCallback(
    (governanceModule?: MarketplaceModule): WorkspaceWriteLease | null => {
      if (governanceModule) {
        const observed = detailObservation.current;
        if (
          observed?.scope !== apiOpts ||
          observed.module !== governanceModule ||
          detailSelection.current !== governanceModule.slug
        )
          return null;
      } else if (!admitsModuleCommand(platformObservation.current, 'tenant')) {
        return null;
      }
      const lease = beginCommand(apiOpts);
      if (!lease) return null;
      if (governanceModule) {
        detailObservation.current = null;
        detailRequest.current += 1;
        setModuleDetailConfirmed(false);
      }
      const owns = () => commandGate.current.owns(lease, activeScope.current);
      return {
        keyFor(identity) {
          const key =
            lifecycleKeys.current.get(identity) ?? crypto.randomUUID();
          if (owns()) lifecycleKeys.current.set(identity, key);
          return key;
        },
        confirmKey(identity) {
          if (owns()) lifecycleKeys.current.delete(identity);
        },
        acknowledge(moduleSlug, revision) {
          if (!owns()) return;
          acknowledgedLifecycleRevisions.current.set(
            moduleSlug,
            Math.max(
              acknowledgedLifecycleRevisions.current.get(moduleSlug) ?? 0,
              revision
            )
          );
        },
        finish: () => reconcileCommand(lease)
      };
    },
    [apiOpts, beginCommand, reconcileCommand]
  );

  const buildActive = isBuildActive(activeBuild);
  useEffect(() => {
    if (buildActive) void refreshOrchestrationState(true);
    const intervalId = window.setInterval(
      () => void refreshOrchestrationState(true),
      buildActive ? 5000 : 30000
    );
    return () => window.clearInterval(intervalId);
  }, [buildActive, refreshOrchestrationState]);

  const handleTransitionAction = async (
    checkpoint: ModuleTransitionCheckpoint,
    action: TransitionAction
  ) => {
    const observed = transitionObservation.current;
    if (
      activeScope.current !== apiOpts ||
      commandGate.current.isBusy() ||
      orchestrationPending.current ||
      !admitsModuleCommand(platformObservation.current, 'tenant') ||
      transitionReadPending.current ||
      !observed ||
      observed.scope !== apiOpts ||
      observed.selection !== transitionSelection.current
    )
      return;
    const item = observed.items.find(
      (value) =>
        value.operationId === checkpoint.operationId &&
        value.revision === checkpoint.revision
    );
    if (!item || !Number.isSafeInteger(item.revision) || item.revision <= 0)
      return;
    const valid =
      action.kind === 'finalize'
        ? item.state === 'OBSERVING' || item.state === 'POINT_OF_NO_RETURN'
        : Boolean(
            action.reason.trim() &&
            item.predecessorDigest &&
            item.recoveryAttemptCount < 1 &&
            (item.state === 'OBSERVING' ||
              item.state === 'INTERVENTION_REQUIRED')
          );
    if (!valid) return;
    const signature = JSON.stringify([
      item.operationId,
      action.kind,
      item.revision,
      action.kind === 'rollback' ? action.reason : null
    ]);
    const key = transitionKeys.current.get(signature) ?? crypto.randomUUID();
    transitionKeys.current.set(signature, key);
    const lease = beginCommand(apiOpts);
    if (!lease) return;
    setPlatformLoading(item.moduleSlug);
    setTransitionActionError(null);
    try {
      if (action.kind === 'finalize') {
        const receipt = await finalizeModuleTransition(
          item.operationId,
          item.revision,
          key,
          apiOpts
        );
        if (!commandGate.current.owns(lease, activeScope.current)) return;
        if (
          receipt.operationId !== item.operationId ||
          !Number.isSafeInteger(receipt.revision) ||
          receipt.revision < item.revision
        ) {
          throw new Error('Transition receipt did not match the command');
        }
      } else {
        const receipt = await rollbackModuleTransition(
          item.operationId,
          item.revision,
          action.reason,
          key,
          apiOpts
        );
        if (!commandGate.current.owns(lease, activeScope.current)) return;
        if (
          !receipt.operationId ||
          !receipt.sourceInstallationId ||
          !receipt.targetInstallationId ||
          receipt.sourceInstallationId === receipt.targetInstallationId ||
          !Number.isSafeInteger(receipt.sourceRevision) ||
          !Number.isSafeInteger(receipt.targetRevision) ||
          receipt.sourceRevision <= 0 ||
          receipt.targetRevision <= 0
        ) {
          // Rollback has a new owner-issued operation ID, unlike finalize.
          throw new Error('Rollback receipt is invalid');
        }
      }
      transitionKeys.current.delete(signature);
      toast.success('Transition command confirmed');
    } catch (error) {
      if (!commandGate.current.owns(lease, activeScope.current)) return;
      setTransitionActionError(
        `Transition outcome not confirmed: ${error instanceof Error ? error.message : 'request failed'}`
      );
    } finally {
      await reconcileCommand(lease);
    }
  };

  const handleToggle = async (slug: string, enabled: boolean) => {
    if (
      activeScope.current !== apiOpts ||
      commandGate.current.isBusy() ||
      !admitsModuleCommand(platformObservation.current, 'tenant')
    ) {
      return;
    }
    const selected = modules.find((candidate) => candidate.moduleSlug === slug);
    if (!selected) {
      toast.error(t('error.load'));
      return;
    }
    const lease = beginCommand(apiOpts);
    if (!lease) return;
    setLoading(slug);
    try {
      const signature = JSON.stringify([
        'toggle',
        slug,
        enabled,
        selected.lifecycleRevision
      ]);
      const idempotencyKey =
        lifecycleKeys.current.get(signature) ?? crypto.randomUUID();
      lifecycleKeys.current.set(signature, idempotencyKey);
      const updated = await toggleModule(
        slug,
        enabled,
        selected.lifecycleRevision,
        idempotencyKey,
        apiOpts
      );
      if (!commandGate.current.owns(lease, activeScope.current)) return;
      lifecycleKeys.current.delete(signature);
      acknowledgedLifecycleRevisions.current.set(
        slug,
        Math.max(
          acknowledgedLifecycleRevisions.current.get(slug) ?? 0,
          updated.revision
        )
      );
      toast.success(updated.enabled ? t('toast.enabled') : t('toast.disabled'));
    } catch (err) {
      if (commandGate.current.owns(lease, activeScope.current)) {
        toast.error(
          `Toggle outcome not confirmed: ${err instanceof Error ? err.message : t('error.load')}`
        );
      }
    } finally {
      await reconcileCommand(lease);
    }
  };

  const openCompositionPreview = useCallback(
    async (change: CompositionChange) => {
      const request = ++compositionPreviewRequest.current;
      const scope = apiOpts;
      setCompositionPreview({ request, change, scope });
      try {
        const plan = await getModuleDependencyPreview(
          change.slug,
          change.action,
          scope,
          change.action === 'INSTALL' ? change.version : undefined
        );
        if (
          request === compositionPreviewRequest.current &&
          activeScope.current === scope
        ) {
          setCompositionPreview({ request, change, scope, plan });
        }
      } catch (error) {
        if (
          request === compositionPreviewRequest.current &&
          activeScope.current === scope
        ) {
          setCompositionPreview({
            request,
            change,
            scope,
            error: error instanceof Error ? error.message : t('error.load')
          });
        }
      }
    },
    [apiOpts, t]
  );
  const handleInstall = useCallback(
    (slug: string, version: string) => {
      void openCompositionPreview({ action: 'INSTALL', slug, version });
    },
    [openCompositionPreview]
  );
  const handleUninstall = useCallback(
    (slug: string) => {
      void openCompositionPreview({ action: 'UNINSTALL', slug });
    },
    [openCompositionPreview]
  );
  const closeCompositionPreview = () => {
    compositionPreviewRequest.current++;
    setCompositionPreview(null);
  };
  const visibleCompositionPreview =
    compositionPreview?.scope === apiOpts ? compositionPreview : null;
  const confirmCompositionPreview = async () => {
    const preview = visibleCompositionPreview;
    if (
      !preview?.plan ||
      preview.request !== compositionPreviewRequest.current ||
      activeScope.current !== preview.scope ||
      commandGate.current.isBusy() ||
      !admitsModuleCommand(platformObservation.current, 'platform') ||
      hasDependencyBlockers(preview.plan)
    ) {
      return;
    }
    const { change, plan, scope } = preview;
    const lease = beginCommand(scope);
    if (!lease) return;
    closeCompositionPreview();
    setPlatformLoading(change.slug);
    const signature = JSON.stringify([
      change.action,
      change.slug,
      change.action === 'INSTALL' ? change.version : null,
      plan.revision
    ]);
    const key = lifecycleKeys.current.get(signature) ?? crypto.randomUUID();
    lifecycleKeys.current.set(signature, key);
    try {
      const build =
        change.action === 'INSTALL'
          ? await installModule(
              change.slug,
              change.version,
              scope,
              plan.revision,
              key
            )
          : await uninstallModule(change.slug, scope, plan.revision, key);
      if (!commandGate.current.owns(lease, activeScope.current)) return;
      lifecycleKeys.current.delete(signature);
      publishActiveBuild(build);
      setBuildHistory((prev) => upsertBuildJob(prev, build));
      toast.success(t('dependency.queued'));
    } catch (err) {
      if (commandGate.current.owns(lease, activeScope.current)) {
        toast.error(
          `Operation outcome not confirmed: ${err instanceof Error ? err.message : t('error.load')}`
        );
      }
    } finally {
      await reconcileCommand(lease);
    }
  };

  const handleUpgrade = async (slug: string, version: string) => {
    if (
      activeScope.current !== apiOpts ||
      commandGate.current.isBusy() ||
      !admitsModuleCommand(platformObservation.current, 'platform')
    )
      return;
    const lease = beginCommand(apiOpts);
    if (!lease) return;
    setPlatformLoading(slug);
    try {
      const snapshot = await getModuleCompositionSnapshot(apiOpts);
      if (!commandGate.current.owns(lease, activeScope.current)) return;
      const signature = JSON.stringify([
        'upgrade',
        slug,
        version,
        snapshot.revision
      ]);
      const key = lifecycleKeys.current.get(signature) ?? crypto.randomUUID();
      lifecycleKeys.current.set(signature, key);
      const build = await upgradeModule(
        slug,
        version,
        apiOpts,
        snapshot.revision,
        key
      );
      if (!commandGate.current.owns(lease, activeScope.current)) return;
      lifecycleKeys.current.delete(signature);
      publishActiveBuild(build);
      setBuildHistory((prev) => upsertBuildJob(prev, build));
      toast.success(
        build.manifestRef.startsWith('platform_candidate:')
          ? `Candidate upgrade requested for ${slug}. The running platform is unchanged.`
          : `Upgrade queued for ${slug}`
      );
    } catch (err) {
      if (commandGate.current.owns(lease, activeScope.current)) {
        toast.error(
          `Operation outcome not confirmed: ${err instanceof Error ? err.message : 'Failed to queue upgrade'}`
        );
      }
    } finally {
      await reconcileCommand(lease);
    }
  };

  const handleInspect = async (slug: string) => {
    detailObservation.current = null;
    detailRequest.current += 1;
    setModuleDetailConfirmed(false);
    setSelectedModuleDetail(catalogMap.get(slug) ?? null);
    if (detailSelection.current === slug) void refreshModuleDetail(slug);
    const nextParams = new URLSearchParams(searchParams.toString());
    nextParams.set('module', slug);
    router.replace(`${pathname}?${nextParams.toString()}`, { scroll: false });
  };

  const handleCloseDetail = () => {
    detailObservation.current = null;
    detailRequest.current += 1;
    setModuleDetailConfirmed(false);
    const nextParams = new URLSearchParams(searchParams.toString());
    nextParams.delete('module');
    const query = nextParams.toString();
    router.replace(query ? `${pathname}?${query}` : pathname, {
      scroll: false
    });
  };

  const handleApplyFilters = async () => {
    try {
      appliedCatalogFiltersRef.current = catalogFilterDraft;
      setAppliedCatalogFilters(catalogFilterDraft);
      await refreshMarketplaceCatalog(catalogFilterDraft);
    } catch (err) {
      toast.error(
        err instanceof Error ? err.message : 'Failed to refresh catalog'
      );
    }
  };

  const handleResetFilters = async () => {
    setCatalogFilterDraft(DEFAULT_FILTERS);
    appliedCatalogFiltersRef.current = DEFAULT_FILTERS;
    setAppliedCatalogFilters(DEFAULT_FILTERS);
    try {
      await refreshMarketplaceCatalog(DEFAULT_FILTERS);
    } catch (err) {
      toast.error(
        err instanceof Error ? err.message : 'Failed to reset catalog'
      );
    }
  };

  const handleModuleSort = (columnId: string) => {
    setModuleSort((prev) => {
      if (prev?.columnId === columnId) {
        return prev.direction === 'asc'
          ? { columnId, direction: 'desc' }
          : null;
      }
      return { columnId, direction: 'asc' };
    });
  };

  const allInstalledModules = useMemo(() => {
    const list = [...coreModules, ...installedOptionalModules];
    if (!moduleSort) return list;
    return [...list].sort((a, b) => {
      let cmp = 0;
      if (moduleSort.columnId === 'module') {
        cmp = a.name.localeCompare(b.name);
      } else if (moduleSort.columnId === 'kind') {
        cmp = a.kind.localeCompare(b.kind);
      } else if (moduleSort.columnId === 'version') {
        cmp = a.version.localeCompare(b.version);
      }
      return moduleSort.direction === 'asc' ? cmp : -cmp;
    });
  }, [coreModules, installedOptionalModules, moduleSort]);

  const buildHistoryColumns: DataTableStaticColumn<BuildJob>[] = useMemo(
    () => [
      {
        id: 'job',
        header: 'Job / Target',
        cell: (build) => (
          <div className='space-y-1 py-1'>
            <p className='text-sm font-medium'>
              {build.modulesDelta || build.reason || build.id}
            </p>
            <p className='text-muted-foreground text-xs'>
              {formatBuildSummary(build)}
            </p>
            {build.errorMessage && (
              <p className='text-destructive text-xs'>{build.errorMessage}</p>
            )}
          </div>
        )
      },
      {
        id: 'status',
        header: 'Status',
        cell: (build) => (
          <Badge
            variant={
              build.status === 'SUCCESS'
                ? 'secondary'
                : build.status === 'FAILED'
                  ? 'destructive'
                  : 'outline'
            }
          >
            {humanizeLabel(build.status)}
          </Badge>
        )
      },
      {
        id: 'stage',
        header: 'Stage & Progress',
        cell: (build) => (
          <div className='min-w-[120px] space-y-1 text-xs'>
            <div className='flex items-center justify-between gap-2'>
              <span className='text-muted-foreground'>
                {humanizeLabel(build.stage)}
              </span>
              <span className='font-mono font-medium'>{build.progress}%</span>
            </div>
            <Progress value={build.progress} className='h-1.5 w-full' />
          </div>
        )
      },
      {
        id: 'createdAt',
        header: 'Created At',
        cell: (build) => (
          <p className='text-muted-foreground text-xs whitespace-nowrap'>
            {formatTimestamp(build.createdAt)}
          </p>
        )
      },
      {
        id: 'logs',
        header: 'Logs',
        cell: (build) =>
          build.logsUrl ? (
            <a
              className='text-primary text-xs whitespace-nowrap underline-offset-4 hover:underline'
              href={build.logsUrl}
              target='_blank'
              rel='noreferrer'
            >
              Open logs
            </a>
          ) : (
            <span className='text-muted-foreground text-xs'>—</span>
          )
      }
    ],
    []
  );

  const installedModulesColumns: DataTableStaticColumn<ModuleInfo>[] = useMemo(
    () => [
      {
        id: 'module',
        header: 'Module',
        sortable: true,
        cell: (module) => (
          <div className='space-y-0.5 py-1'>
            <div className='flex items-center gap-2'>
              <span className='text-sm font-medium'>{module.name}</span>
              <code className='bg-muted text-muted-foreground rounded px-1.5 py-0.5 font-mono text-[11px]'>
                {module.moduleSlug}
              </code>
            </div>
            <p className='text-muted-foreground line-clamp-1 text-xs'>
              {module.description}
            </p>
          </div>
        )
      },
      {
        id: 'kind',
        header: 'Type',
        sortable: true,
        cell: (module) => {
          const systemModule =
            installedMap.get(module.moduleSlug)?.required ??
            module.kind === 'core';
          return (
            <Badge
              variant={systemModule ? 'secondary' : 'outline'}
              className='gap-1 text-xs whitespace-nowrap'
            >
              {systemModule && (
                <IconShieldLock className='h-3 w-3' aria-hidden='true' />
              )}
              {systemModule
                ? t('badge.core')
                : module.kind === 'core'
                  ? t('badge.extension')
                  : 'Optional'}
            </Badge>
          );
        }
      },
      {
        id: 'version',
        header: 'Version',
        sortable: true,
        cell: (module) => {
          const installed = installedMap.get(module.moduleSlug);
          const hasUpdate = Boolean(
            installed?.version &&
            module.version &&
            installed.version !== module.version
          );
          return (
            <div className='space-y-0.5 text-xs whitespace-nowrap'>
              <span className='font-mono'>
                v{installed?.version ?? module.version}
              </span>
              {hasUpdate && (
                <div>
                  <Badge
                    variant='outline'
                    className='border-amber-300 text-[10px] text-amber-600'
                  >
                    Update v{module.version}
                  </Badge>
                </div>
              )}
            </div>
          );
        }
      },
      {
        id: 'status',
        header: 'Status',
        cell: (module) => {
          const isCore = module.kind === 'core';
          const isInstalled = isCore || installedSet.has(module.moduleSlug);
          const tenantEnabled = isCore || (isInstalled && module.enabled);
          if (isCore) {
            return (
              <Badge variant='secondary' className='text-xs whitespace-nowrap'>
                {t('always_active')}
              </Badge>
            );
          }
          return (
            <div className='flex items-center gap-2'>
              <Switch
                checked={tenantEnabled}
                disabled={!tenantStateKnown || workspaceBusy || !isInstalled}
                onCheckedChange={(checked) =>
                  handleToggle(module.moduleSlug, checked)
                }
              />
              <span className='text-muted-foreground text-xs'>
                {tenantEnabled ? t('enabled') : t('disabled')}
              </span>
            </div>
          );
        }
      },
      {
        id: 'actions',
        header: 'Actions',
        cell: (module) => {
          const isCore = module.kind === 'core';
          return (
            <div className='flex items-center justify-end gap-1.5 whitespace-nowrap'>
              <Button
                variant='ghost'
                size='sm'
                className='h-8 px-2 text-xs'
                onClick={() => handleInspect(module.moduleSlug)}
              >
                Details
              </Button>
              <Button
                variant='outline'
                size='sm'
                className='h-8 px-2 text-xs'
                onClick={() => void openSettings(module.moduleSlug)}
              >
                Settings
              </Button>
              {!isCore && (
                <Button
                  variant='outline'
                  size='sm'
                  className='text-destructive hover:text-destructive h-8 px-2 text-xs'
                  disabled={
                    !platformStateKnown || Boolean(activeBuild) || workspaceBusy
                  }
                  onClick={() => handleUninstall(module.moduleSlug)}
                >
                  {platformLoading === module.moduleSlug
                    ? 'Queueing...'
                    : 'Uninstall'}
                </Button>
              )}
            </div>
          );
        }
      }
    ],
    [
      activeBuild,
      platformStateKnown,
      tenantStateKnown,
      handleInspect,
      handleToggle,
      handleUninstall,
      installedMap,
      installedSet,
      loading,
      platformLoading,
      workspaceBusy,
      t,
      openSettings
    ]
  );

  const moduleErrors = [...loadErrors, ...orchestrationErrors];
  return (
    <div className='space-y-8'>
      {moduleErrors.length > 0 && (
        <Card className='border-destructive/30 bg-destructive/5'>
          <CardHeader>
            <CardTitle className='text-base'>
              Module data is partially unavailable
            </CardTitle>
            <CardDescription>
              The admin shell remains usable, but some module registry calls
              failed.
            </CardDescription>
          </CardHeader>
          <CardContent>
            <ul className='text-muted-foreground list-disc space-y-1 pl-5 text-sm'>
              {moduleErrors.map((error) => (
                <li key={error}>{error}</li>
              ))}
            </ul>
          </CardContent>
        </Card>
      )}

      <Card>
        <CardHeader className='pb-3'>
          <CardTitle className='text-sm font-medium'>
            Admin surface policy
          </CardTitle>
          <CardDescription>
            {isShowcaseSurface
              ? 'Next admin is a showcase surface. Dedicated module UI appears only where a module is explicitly marked with Next showcase support.'
              : 'Leptos admin is the canonical operator surface for module UI and ongoing module parity.'}
          </CardDescription>
        </CardHeader>
        <CardContent className='flex flex-wrap items-center gap-2 pt-0'>
          <Badge variant='secondary'>
            {isShowcaseSurface
              ? 'Current: Next showcase'
              : 'Current: Leptos canonical'}
          </Badge>
          <Badge variant='outline'>Primary modules target Leptos first</Badge>
        </CardContent>
      </Card>

      <div className='grid gap-4 xl:grid-cols-[minmax(0,1.4fr)_repeat(3,minmax(0,0.8fr))]'>
        <Card className='xl:col-span-2'>
          <CardHeader>
            <CardTitle className='flex items-center gap-2 text-base'>
              <IconBolt className='h-5 w-5' />
              Build orchestration
            </CardTitle>
            <CardDescription>
              Install, uninstall, and upgrade actions queue a shared rebuild for
              both admin stacks.
            </CardDescription>
          </CardHeader>
          <CardContent className='space-y-4'>
            {latestBuild ? (
              <>
                <div className='flex items-center justify-between gap-3'>
                  <div className='space-y-1'>
                    <div className='flex items-center gap-2'>
                      <Badge variant='outline'>
                        {humanizeLabel(latestBuild.status)}
                      </Badge>
                      <span className='text-muted-foreground text-xs'>
                        {humanizeLabel(latestBuild.stage)}
                      </span>
                    </div>
                    <p className='text-sm font-medium'>
                      {latestBuild.modulesDelta ||
                        latestBuild.reason ||
                        'Platform module rebuild'}
                    </p>
                    <p className='text-muted-foreground text-xs'>
                      Updated {formatTimestamp(latestBuild.updatedAt)}
                    </p>
                  </div>
                  <span className='text-sm font-semibold'>
                    {latestBuild.progress}%
                  </span>
                </div>
                {latestBuild.manifestRef.startsWith('platform_candidate:') && (
                  <p className='text-muted-foreground text-xs'>
                    Candidate build only. A successful build does not install,
                    remove, or upgrade the module on the running platform.
                  </p>
                )}
                <Progress value={latestBuild.progress} />
                <p className='text-muted-foreground text-xs'>
                  {!activeBuildKnown
                    ? 'Active platform build is unavailable. The last returned history entry is shown for context.'
                    : activeBuild
                      ? 'Platform actions stay locked until the current build finishes.'
                      : 'No active build. The latest history entry is shown for context.'}
                </p>
                {isBuildActive(activeBuild) && (
                  <p className='text-muted-foreground text-xs'>
                    Live refresh is active every 5 seconds while this build is
                    running.
                  </p>
                )}
              </>
            ) : (
              <p className='text-muted-foreground text-sm'>
                {!activeBuildKnown
                  ? 'Active platform build is unavailable.'
                  : !buildHistoryKnown
                    ? 'No active build. Build history is unavailable.'
                    : 'No platform builds yet. The first install, uninstall, or upgrade will queue one.'}
              </p>
            )}
          </CardContent>
        </Card>

        <Card>
          <CardHeader className='pb-3'>
            <CardTitle className='text-sm font-medium'>Installed</CardTitle>
          </CardHeader>
          <CardContent>
            <p className='text-3xl font-semibold'>{visibleInstalledCount}</p>
            <p className='text-muted-foreground mt-2 text-xs'>
              Core and optional modules visible to this admin workspace.
            </p>
          </CardContent>
        </Card>

        <Card>
          <CardHeader className='pb-3'>
            <CardTitle className='text-sm font-medium'>Marketplace</CardTitle>
          </CardHeader>
          <CardContent>
            <p className='text-3xl font-semibold'>
              {marketplaceModules.length}
            </p>
            <p className='text-muted-foreground mt-2 text-xs'>
              Optional modules available to add into modules.toml.
            </p>
          </CardContent>
        </Card>

        <Card>
          <CardHeader className='pb-3'>
            <CardTitle className='text-sm font-medium'>Updates</CardTitle>
          </CardHeader>
          <CardContent>
            <p className='text-3xl font-semibold'>{updateCandidates.length}</p>
            <p className='text-muted-foreground mt-2 text-xs'>
              Version-pinned modules that can be upgraded from this screen.
            </p>
          </CardContent>
        </Card>
      </div>

      <Card>
        <CardHeader className='pb-3'>
          <CardTitle className='text-base'>Catalog filters</CardTitle>
          <CardDescription>
            Narrow Marketplace and Updates to the modules you actually want to
            review.
          </CardDescription>
        </CardHeader>
        <CardContent className='space-y-4'>
          <div className='grid gap-3 lg:grid-cols-[minmax(0,2fr)_repeat(3,minmax(0,1fr))_auto_auto]'>
            <Input
              value={catalogFilterDraft.search}
              onChange={(event) =>
                setCatalogFilterDraft((prev) => ({
                  ...prev,
                  search: event.target.value
                }))
              }
              placeholder='Search by name, slug, or description'
            />
            <Select
              value={catalogFilterDraft.category}
              onValueChange={(value) =>
                setCatalogFilterDraft((prev) => ({ ...prev, category: value }))
              }
            >
              <SelectTrigger className='w-full'>
                <SelectValue placeholder='Category' />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value='all'>All categories</SelectItem>
                {knownCategories.map((category) => (
                  <SelectItem key={category} value={category}>
                    {humanizeLabel(category)}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
            <Select
              value={catalogFilterDraft.source}
              onValueChange={(value) =>
                setCatalogFilterDraft((prev) => ({ ...prev, source: value }))
              }
            >
              <SelectTrigger className='w-full'>
                <SelectValue placeholder='Source' />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value='all'>All sources</SelectItem>
                {knownSources.map((source) => (
                  <SelectItem key={source} value={source}>
                    {humanizeLabel(source)}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
            <Select
              value={catalogFilterDraft.trustLevel}
              onValueChange={(value) =>
                setCatalogFilterDraft((prev) => ({
                  ...prev,
                  trustLevel: value
                }))
              }
            >
              <SelectTrigger className='w-full'>
                <SelectValue placeholder='Trust' />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value='all'>All trust levels</SelectItem>
                <SelectItem value='core'>Core</SelectItem>
                <SelectItem value='verified'>Verified</SelectItem>
                <SelectItem value='unverified'>Unverified</SelectItem>
                <SelectItem value='private'>Private</SelectItem>
              </SelectContent>
            </Select>
            <Button
              variant={
                catalogFilterDraft.onlyCompatible ? 'default' : 'outline'
              }
              type='button'
              onClick={() =>
                setCatalogFilterDraft((prev) => ({
                  ...prev,
                  onlyCompatible: !prev.onlyCompatible
                }))
              }
            >
              {catalogFilterDraft.onlyCompatible
                ? 'Compatible only'
                : 'Include risks'}
            </Button>
            <Button
              variant={catalogFilterDraft.installedOnly ? 'default' : 'outline'}
              type='button'
              onClick={() =>
                setCatalogFilterDraft((prev) => ({
                  ...prev,
                  installedOnly: !prev.installedOnly
                }))
              }
            >
              {catalogFilterDraft.installedOnly
                ? 'Installed only'
                : 'All install states'}
            </Button>
          </div>
          <div className='flex flex-wrap items-center justify-between gap-3'>
            <div className='flex flex-wrap items-center gap-2 text-xs'>
              <Badge variant='secondary'>
                {catalogRefreshing ? 'Refreshing catalog' : 'Catalog ready'}
              </Badge>
              {JSON.stringify(catalogFilterDraft) !==
                JSON.stringify(appliedCatalogFilters) && (
                <Badge variant='outline'>Pending changes</Badge>
              )}
              {appliedCatalogFilters.search && (
                <Badge variant='outline'>
                  Search: {appliedCatalogFilters.search}
                </Badge>
              )}
              {appliedCatalogFilters.category !== 'all' && (
                <Badge variant='outline'>
                  Category: {humanizeLabel(appliedCatalogFilters.category)}
                </Badge>
              )}
              {appliedCatalogFilters.source !== 'all' && (
                <Badge variant='outline'>
                  Source: {humanizeLabel(appliedCatalogFilters.source)}
                </Badge>
              )}
              {appliedCatalogFilters.trustLevel !== 'all' && (
                <Badge variant='outline'>
                  Trust: {humanizeLabel(appliedCatalogFilters.trustLevel)}
                </Badge>
              )}
              {appliedCatalogFilters.onlyCompatible && (
                <Badge variant='outline'>Compatible only</Badge>
              )}
              {appliedCatalogFilters.installedOnly && (
                <Badge variant='outline'>Installed only</Badge>
              )}
            </div>
            <div className='flex items-center gap-2'>
              <Button
                variant='outline'
                type='button'
                disabled={catalogRefreshing}
                onClick={() => void handleResetFilters()}
              >
                Reset
              </Button>
              <Button
                type='button'
                disabled={catalogRefreshing}
                onClick={() => void handleApplyFilters()}
              >
                {catalogRefreshing ? 'Refreshing...' : 'Apply filters'}
              </Button>
            </div>
          </div>
        </CardContent>
      </Card>

      {selectedModuleSlug && (
        <ModuleDetailPanel
          adminSurface={adminSurface}
          slug={selectedModuleSlug}
          module={
            selectedModuleDetail?.slug === selectedModuleSlug &&
            searchParams.get('module') === selectedModuleSlug
              ? marketplaceDetailForScope(
                  selectedModuleDetail,
                  moduleDetailScope,
                  apiOpts,
                  moduleDetailConfirmed
                )
              : null
          }
          loading={moduleDetailLoading}
          onClose={handleCloseDetail}
          apiOpts={apiOpts}
          governanceReady={
            moduleDetailConfirmed && moduleDetailScope === apiOpts
          }
          writeBlocked={workspaceBusy}
          beginGovernanceWrite={beginChildWrite}
          onRefresh={() => {
            if (selectedModuleSlug && !commandGate.current.isBusy())
              void refreshModuleDetail(selectedModuleSlug);
          }}
        />
      )}

      <Dialog
        open={visibleCompositionPreview !== null}
        onOpenChange={(open) => {
          if (!open) closeCompositionPreview();
        }}
      >
        <DialogContent className='max-h-[80vh] overflow-y-auto'>
          <DialogHeader>
            <DialogTitle>{t('dependency.preview')}</DialogTitle>
            <DialogDescription>
              {visibleCompositionPreview &&
                `${t(visibleCompositionPreview.change.action === 'INSTALL' ? 'dependency.install' : 'dependency.uninstall')} · ${visibleCompositionPreview.change.slug}`}
            </DialogDescription>
          </DialogHeader>
          {visibleCompositionPreview?.error ? (
            <p role='alert' className='text-destructive'>
              {visibleCompositionPreview.error}
            </p>
          ) : visibleCompositionPreview?.plan ? (
            <div className='space-y-3 text-sm'>
              {!hasDependencyBlockers(visibleCompositionPreview.plan) && (
                <p>{t('dependency.no_blockers')}</p>
              )}
              {(
                [
                  [
                    t('dependency.missing'),
                    visibleCompositionPreview.plan.missingDependencies
                  ],
                  [
                    t('dependency.dependents'),
                    visibleCompositionPreview.plan.blockingDependents
                  ],
                  [
                    t('dependency.retained'),
                    visibleCompositionPreview.plan.retainedDependencies
                  ]
                ] as const
              ).map(
                ([label, slugs]) =>
                  slugs.length > 0 && (
                    <div key={label}>
                      <p className='font-medium'>{label}</p>
                      <ul className='list-disc ps-5'>
                        {slugs.map((slug) => (
                          <li key={slug}>{slug}</li>
                        ))}
                      </ul>
                    </div>
                  )
              )}
              {visibleCompositionPreview.plan.blockedReason && (
                <p role='alert' className='text-destructive'>
                  {visibleCompositionPreview.plan.blockedReason}
                </p>
              )}
              <p className='text-muted-foreground'>
                {t('dependency.no_cascade')}
              </p>
            </div>
          ) : (
            <p role='status'>{t('dependency.loading')}</p>
          )}
          <DialogFooter>
            <Button variant='outline' onClick={closeCompositionPreview}>
              {t('dependency.close')}
            </Button>
            <Button
              disabled={
                !visibleCompositionPreview?.plan ||
                hasDependencyBlockers(visibleCompositionPreview.plan) ||
                Boolean(!platformStateKnown || workspaceBusy || activeBuild)
              }
              onClick={() => void confirmCompositionPreview()}
            >
              {t('dependency.confirm')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
      {settingsDialog.open && settingsDialog.scope === apiOpts && (
        <ModuleSettingsDialog
          key={settingsDialog.request}
          moduleSlug={settingsDialog.slug}
          initialSettings={settingsDialog.settings}
          settingsSchema={settingsDialog.settingsSchema}
          enabledModules={enabledModules}
          expectedRevision={settingsDialog.revision}
          open={settingsDialog.open}
          onOpenChange={(open) => {
            if (activeScope.current !== settingsDialog.scope) return;
            setSettingsDialog((prev) =>
              activeScope.current === settingsDialog.scope &&
              prev.request === settingsDialog.request &&
              prev.scope === settingsDialog.scope
                ? { ...prev, open }
                : prev
            );
          }}
          beginWrite={beginChildWrite}
          writeBlocked={workspaceBusy || !tenantStateKnown}
          apiOpts={apiOpts}
          settingsExtension={
            settingsDialog.siteLanguages
              ? (context) =>
                  context.visibleSettingKeys.includes(SHOP_URLS_SETTING) &&
                  settingsDialog.siteLanguages ? (
                    <CommerceShopRoutesFields
                      {...context}
                      languages={settingsDialog.siteLanguages}
                    />
                  ) : null
              : undefined
          }
          settingsFields={
            settingsDialog.slug === 'forum'
              ? ({
                  settingsText,
                  onSettingsTextChange,
                  onFieldValidityChange,
                  disabled
                }) => (
                  <ForumModuleSettingsFields
                    settingsText={settingsText}
                    onSettingsTextChange={onSettingsTextChange}
                    onFieldValidityChange={onFieldValidityChange}
                    disabled={disabled}
                  />
                )
              : settingsDialog.slug === 'blog'
                ? ({ settingsText, onSettingsTextChange, disabled }) => (
                    <BlogModuleSettingsFields
                      settingsText={settingsText}
                      onSettingsTextChange={onSettingsTextChange}
                      disabled={disabled}
                    />
                  )
                : undefined
          }
        />
      )}

      <Tabs defaultValue='installed' className='space-y-6'>
        <TabsList>
          <TabsTrigger value='installed'>Installed</TabsTrigger>
          <TabsTrigger value='marketplace'>Marketplace</TabsTrigger>
          <TabsTrigger value='updates'>Updates</TabsTrigger>
        </TabsList>

        <TabsContent value='installed' className='space-y-6'>
          <RecoveryWorkspace
            key={apiOpts.expectedSessionId}
            apiOpts={apiOpts}
            beginWrite={beginChildWrite}
            writeBlocked={workspaceBusy || !tenantStateKnown}
            pendingCommands={recoveryCommands.current}
          />
          <Card>
            <CardHeader>
              <CardTitle className='text-base'>Build history</CardTitle>
              <CardDescription>
                Recent rebuild jobs requiring host-global read authority.
              </CardDescription>
            </CardHeader>
            <CardContent>
              {buildHistoryKnown ? (
                <DataTableStatic
                  rows={buildHistory}
                  columns={buildHistoryColumns}
                  getRowKey={(build: BuildJob) => build.id}
                  density='compact'
                  emptyState={<DataTableEmptyState message='No builds yet.' />}
                />
              ) : (
                <p role='status' className='text-muted-foreground text-sm'>
                  Build history is unavailable.
                </p>
              )}
            </CardContent>
          </Card>

          <div className='flex items-center justify-between gap-4'>
            <div className='flex items-center gap-2'>
              <h2 className='text-lg font-semibold'>Installed Modules</h2>
              <Badge variant='outline' className='text-xs'>
                {coreModules.length + installedOptionalModules.length} total
              </Badge>
            </div>
            <div className='bg-muted/40 flex items-center gap-1 rounded-lg border p-0.5'>
              <Button
                variant={installedViewMode === 'grid' ? 'secondary' : 'ghost'}
                size='sm'
                className='h-7 gap-1.5 px-2.5 text-xs'
                onClick={() => setInstalledViewMode('grid')}
              >
                <IconLayoutGrid className='h-3.5 w-3.5' />
                <span>Grid</span>
              </Button>
              <Button
                variant={installedViewMode === 'table' ? 'secondary' : 'ghost'}
                size='sm'
                className='h-7 gap-1.5 px-2.5 text-xs'
                onClick={() => setInstalledViewMode('table')}
              >
                <IconTable className='h-3.5 w-3.5' />
                <span>Table</span>
              </Button>
            </div>
          </div>

          {installedViewMode === 'table' ? (
            <Card>
              <CardContent className='pt-6'>
                <DataTableStatic
                  rows={allInstalledModules}
                  columns={installedModulesColumns}
                  getRowKey={(module: ModuleInfo) => module.moduleSlug}
                  density='compact'
                  sort={moduleSort}
                  onSort={handleModuleSort}
                  emptyState={
                    <DataTableEmptyState
                      message={
                        tenantStateKnown
                          ? 'No modules installed.'
                          : 'Installed modules could not be confirmed.'
                      }
                    />
                  }
                />
              </CardContent>
            </Card>
          ) : (
            <>
              <div className='space-y-3'>
                <div className='flex items-center gap-2'>
                  <IconShieldLock className='text-muted-foreground h-5 w-5' />
                  <h3 className='text-lg font-semibold'>{t('section.core')}</h3>
                  <Badge variant='secondary' className='text-xs'>
                    {t('always_active')}
                  </Badge>
                </div>
                <div className='grid gap-4 md:grid-cols-2 xl:grid-cols-3'>
                  {coreModules.map((module) => (
                    <ModuleCard
                      key={module.moduleSlug}
                      module={module}
                      systemModule
                      catalogModule={catalogMap.get(module.moduleSlug) ?? null}
                      loading={loading === module.moduleSlug}
                      platformLoading={platformLoading === module.moduleSlug}
                      platformInstalled
                      platformBusy={Boolean(
                        !platformStateKnown || workspaceBusy || activeBuild
                      )}
                      platformVersion={
                        installedMap.get(module.moduleSlug)?.version
                      }
                      recommendedVersion={module.version}
                      onInspect={handleInspect}
                      onConfigureSettings={(slug) => void openSettings(slug)}
                    />
                  ))}
                </div>
              </div>

              <div className='space-y-3'>
                <div className='flex items-center gap-2'>
                  <IconPackage className='text-muted-foreground h-5 w-5' />
                  <h3 className='text-lg font-semibold'>
                    {t('section.optional')}
                  </h3>
                  <Badge variant='outline' className='text-xs'>
                    {installedOptionalModules.length} installed
                  </Badge>
                </div>
                {installedOptionalModules.length > 0 ? (
                  <div className='grid gap-4 md:grid-cols-2 xl:grid-cols-3'>
                    {installedOptionalModules.map((module) => (
                      <ModuleCard
                        key={module.moduleSlug}
                        module={module}
                        systemModule={false}
                        catalogModule={
                          catalogMap.get(module.moduleSlug) ?? null
                        }
                        loading={Boolean(loading)}
                        tenantToggleBlocked={!tenantStateKnown || workspaceBusy}
                        platformLoading={platformLoading === module.moduleSlug}
                        platformInstalled
                        platformBusy={Boolean(
                          !platformStateKnown || workspaceBusy || activeBuild
                        )}
                        platformVersion={
                          installedMap.get(module.moduleSlug)?.version
                        }
                        recommendedVersion={module.version}
                        onToggle={handleToggle}
                        onInspect={handleInspect}
                        onUninstall={handleUninstall}
                        onConfigureSettings={(slug) => void openSettings(slug)}
                      />
                    ))}
                  </div>
                ) : (
                  <Card>
                    <CardContent className='pt-6'>
                      <p className='text-muted-foreground text-sm'>
                        {tenantStateKnown
                          ? 'No optional modules are installed yet. Use the Marketplace tab to queue the first install.'
                          : 'Installed modules could not be confirmed.'}
                      </p>
                    </CardContent>
                  </Card>
                )}
              </div>
            </>
          )}
        </TabsContent>

        <TabsContent
          value='marketplace'
          forceMount
          className='space-y-6 data-[state=inactive]:hidden'
        >
          <ArtifactAdmissionPanel
            catalog={marketplaceModules}
            apiOpts={apiOpts}
            writeBlocked={workspaceBusy}
            beginWrite={beginAdmissionWrite}
          />
          <ArtifactInventoryPanel
            apiOpts={apiOpts}
            writeBlocked={workspaceBusy}
            beginWrite={beginAdmissionWrite}
            refreshEpoch={artifactInventoryEpoch}
          />
          <Card>
            <CardHeader>
              <CardTitle className='flex items-center gap-2 text-base'>
                <IconShoppingBag className='h-5 w-5' />
                Catalog workspace
              </CardTitle>
              <CardDescription>
                Modules here are known to the platform registry but not yet
                present in modules.toml.
              </CardDescription>
            </CardHeader>
          </Card>

          {registryFreshness.length > 0 && (
            <Card>
              <CardHeader>
                <CardTitle className='text-base'>
                  Federated registry freshness
                </CardTitle>
                <CardDescription>
                  Current status and last successful catalog access for every
                  configured registry.
                </CardDescription>
              </CardHeader>
              <CardContent className='grid gap-3 md:grid-cols-2 xl:grid-cols-3'>
                {registryFreshness.map((registry) => (
                  <div
                    key={registry.registryId}
                    className='rounded-lg border p-4'
                  >
                    <div className='flex items-center justify-between gap-3'>
                      <span className='font-mono text-sm font-medium'>
                        {registry.registryId}
                      </span>
                      <Badge variant={registryStatusVariant(registry.status)}>
                        {humanizeLabel(registry.status)}
                      </Badge>
                    </div>
                    <dl className='text-muted-foreground mt-3 space-y-2 text-xs'>
                      <div className='flex items-center justify-between gap-3'>
                        <dt>Last success</dt>
                        <dd className='text-foreground font-mono'>
                          {formatRegistryLastSuccess(
                            registry.lastSuccessUnixMs
                          )}
                        </dd>
                      </div>
                      <div className='flex items-center justify-between gap-3'>
                        <dt>Consecutive failures</dt>
                        <dd className='text-foreground font-mono'>
                          {registry.consecutiveFailures}
                        </dd>
                      </div>
                    </dl>
                  </div>
                ))}
              </CardContent>
            </Card>
          )}

          {marketplaceModules.length > 0 ? (
            <div className='grid gap-4 md:grid-cols-2 xl:grid-cols-3'>
              {marketplaceModules.map((module) => (
                <ModuleCard
                  key={module.slug}
                  module={catalogEntryToModuleInfo(module)}
                  catalogModule={module}
                  loading={loading === module.slug}
                  platformLoading={platformLoading === module.slug}
                  platformInstalled={false}
                  platformBusy={Boolean(
                    !platformStateKnown || workspaceBusy || activeBuild
                  )}
                  recommendedVersion={module.latestVersion}
                  onInspect={handleInspect}
                  onInstall={handleInstall}
                />
              ))}
            </div>
          ) : (
            <Card>
              <CardContent className='pt-6'>
                <p className='text-muted-foreground text-sm'>
                  {platformStateKnown
                    ? 'All optional registry modules are already installed in the platform manifest.'
                    : 'Available modules could not be confirmed.'}
                </p>
              </CardContent>
            </Card>
          )}
        </TabsContent>

        <TabsContent value='updates' className='space-y-6'>
          <Card>
            <CardHeader>
              <CardTitle className='flex items-center gap-2 text-base'>
                <IconRefresh className='h-5 w-5' />
                Versioned updates
              </CardTitle>
              <CardDescription>
                Only modules with an explicit installed version and a newer
                registry version appear here.
              </CardDescription>
            </CardHeader>
          </Card>

          <Button
            variant='outline'
            disabled={workspaceBusy || transitionReading}
            onClick={() => void refreshTransitions()}
          >
            Refresh transitions
          </Button>
          {transitionScope === apiOpts && transitionActionError && (
            <p role='alert' className='text-destructive text-sm'>
              {transitionActionError}
            </p>
          )}
          {transitionScope === apiOpts && transitionError && (
            <p role='alert' className='text-destructive text-sm'>
              {transitionError}
            </p>
          )}
          {retentionScope === apiOpts && retentionError && (
            <p role='alert' className='text-destructive text-sm'>
              {retentionError}
            </p>
          )}
          {transitionScope === apiOpts &&
            activeTransitions.map((checkpoint) => (
              <TransitionControlCard
                key={checkpoint.operationId}
                checkpoint={checkpoint}
                retentionHolds={
                  retentionScope === apiOpts && !retentionError
                    ? retentionHolds
                    : undefined
                }
                busy={Boolean(
                  workspaceBusy ||
                  !tenantStateKnown ||
                  transitionReading ||
                  transitionError
                )}
                onAction={(value, action) =>
                  void handleTransitionAction(value, action)
                }
              />
            ))}

          {transitionScope === apiOpts &&
            activeTransitions.length === 0 &&
            retentionScope === apiOpts &&
            retentionHolds.length > 0 && (
              <Card>
                <CardHeader className='pb-3'>
                  <CardTitle className='text-muted-foreground text-xs font-semibold tracking-wider uppercase'>
                    Active Platform Retention Holds ({retentionHolds.length})
                  </CardTitle>
                </CardHeader>
                <CardContent className='space-y-2 font-mono text-xs'>
                  {retentionHolds.map((hold) => (
                    <div
                      key={hold.holdId}
                      className='flex items-center justify-between border-b pb-1 last:border-b-0'
                    >
                      <span className='text-foreground'>
                        {hold.targetType}: {hold.targetIdentity}
                      </span>
                      <Badge variant='secondary'>{hold.kind}</Badge>
                    </div>
                  ))}
                </CardContent>
              </Card>
            )}

          {updateCandidates.length > 0 ? (
            <div className='grid gap-4 md:grid-cols-2 xl:grid-cols-3'>
              {updateCandidates.map(({ module, installedModule }) => (
                <ModuleUpdateCard
                  key={module.slug}
                  module={module}
                  installedModule={installedModule}
                  loading={platformLoading === module.slug}
                  platformBusy={Boolean(
                    !platformStateKnown || workspaceBusy || activeBuild
                  )}
                  onInspect={handleInspect}
                  onUpgrade={handleUpgrade}
                />
              ))}
            </div>
          ) : (
            <Card>
              <CardContent className='space-y-2 pt-6'>
                <p className='text-sm font-medium'>
                  No pinned module updates detected.
                </p>
                <p className='text-muted-foreground text-sm'>
                  Path-based local modules follow the current repository state
                  and therefore do not show a separate version upgrade action.
                </p>
              </CardContent>
            </Card>
          )}
        </TabsContent>
      </Tabs>
    </div>
  );
}
