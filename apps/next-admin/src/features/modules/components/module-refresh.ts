/** Compare the exact captured request scope and sequence, never tenant labels alone. */
export function isModuleRefreshCurrent<T extends object>(
  expectedScope: T,
  currentScope: T | null,
  expectedRequest: number,
  currentRequest: number
): boolean {
  return expectedScope === currentScope && expectedRequest === currentRequest;
}

/** Read composition after observing the build, including when it just finished. */
export async function readModuleOrchestration<
  Build,
  History,
  Registry,
  Installed
>(
  readBuild: () => Promise<Build>,
  readHistory: () => Promise<History>,
  readRegistry: () => Promise<Registry>,
  readInstalled: () => Promise<Installed>
) {
  const buildRead = Promise.allSettled([readBuild()] as const);
  const historyRead = Promise.allSettled([readHistory()] as const);
  const [build] = await buildRead;
  const [[history], [modules]] = await Promise.all([
    historyRead,
    Promise.allSettled([Promise.all([readRegistry(), readInstalled()])])
  ]);
  return { build, history, modules };
}

export function moduleOrchestrationErrors({
  build,
  history,
  modules
}: {
  build: PromiseSettledResult<unknown>;
  history: PromiseSettledResult<unknown>;
  modules: PromiseSettledResult<unknown>;
}): string[] {
  const reads = [
    ['active build', build],
    ['build history', history],
    ['installed module composition', modules]
  ] as const;
  return reads.flatMap(([label, result]) =>
    result.status === 'rejected'
      ? [
          `${label}: ${result.reason instanceof Error ? result.reason.message : 'request failed'}`
        ]
      : []
  );
}

/** A registry refresh must not regress a lifecycle revision acknowledged locally. */
export function reconcileModuleRegistry<
  T extends { moduleSlug: string; enabled: boolean; lifecycleRevision: number }
>(previous: T[], incoming: T[]): T[] {
  const current = new Map(
    previous.map((module) => [module.moduleSlug, module])
  );
  return incoming.map((module) => {
    const known = current.get(module.moduleSlug);
    return known && known.lifecycleRevision > module.lifecycleRevision
      ? {
          ...module,
          enabled: known.enabled,
          lifecycleRevision: known.lifecycleRevision
        }
      : module;
  });
}

/** A write receipt confirms intent/revision, not effective policy. Do not
 * publish a present registry row that predates an acknowledged write. */
export function requireAcknowledgedModuleRevisions<
  T extends { moduleSlug: string; lifecycleRevision: number }
>(modules: T[], acknowledged: ReadonlyMap<string, number>): T[] {
  for (const module of modules) {
    if (module.lifecycleRevision < (acknowledged.get(module.moduleSlug) ?? 0)) {
      throw new Error('Module registry is behind an acknowledged write');
    }
  }
  return modules;
}
