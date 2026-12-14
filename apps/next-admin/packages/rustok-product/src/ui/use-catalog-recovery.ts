'use client';

import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState
} from 'react';
import {
  beginCatalogBatch,
  browserCatalogBatch,
  catalogStorageKey,
  firstPending,
  resumeCatalogBatch,
  validCatalogTargets,
  withProductWriteLock,
  CATALOG_RECOVERY_UNAVAILABLE,
  MAX_CATALOG_BATCH,
  type CatalogBatch,
  type CatalogOperation
} from '../catalog-batch';
import { pendingEditorWrites } from '../write-journal';
import { sendCatalogItem } from '../transport/catalog-commands';
import type { ProductSession } from '../transport/editor-commands';

export function useCatalogRecovery(
  session: ProductSession | null,
  reload: () => void
) {
  const identity = session
    ? JSON.stringify([
        session.tenantId,
        session.actorId,
        session.expectedSessionId
      ])
    : null;
  const authority = useRef<{ identity: string | null } | null>(null);
  const running = useRef(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [projection, setProjection] = useState<{
    identity: string;
    batch: CatalogBatch | null;
  } | null>(null);
  const driver = useMemo(() => {
    if (!session || typeof window === 'undefined') return null;
    try {
      return browserCatalogBatch(session);
    } catch {
      return null;
    }
  }, [session]);
  useLayoutEffect(() => {
    const mounted = { identity };
    authority.current = mounted;
    return () => {
      if (authority.current === mounted) authority.current = null;
    };
  }, [identity]);
  const restore = useCallback(() => {
    if (!identity || !driver) {
      setProjection(null);
      return;
    }
    try {
      setProjection({ identity, batch: driver.read() });
      setError(null);
    } catch {
      setProjection(null);
      setError(CATALOG_RECOVERY_UNAVAILABLE);
    }
  }, [driver, identity]);
  useEffect(() => {
    restore();
    if (!session) return;
    const key = catalogStorageKey(session);
    const changed = (event: StorageEvent) => {
      if (!running.current && (event.key === key || event.key === null))
        restore();
    };
    window.addEventListener('storage', changed);
    window.addEventListener('popstate', restore);
    return () => {
      window.removeEventListener('storage', changed);
      window.removeEventListener('popstate', restore);
    };
  }, [session, restore]);
  const ready = !!identity && projection?.identity === identity;
  const batch = ready ? (projection?.batch ?? null) : null;
  const run = useCallback(
    async (request: { operation: CatalogOperation; ids: string[] } | null) => {
      if (!driver || !session || !identity || !ready || running.current)
        return false;
      if (
        request &&
        (!validCatalogTargets(request.ids) || firstPending(batch))
      ) {
        setError(
          `Select 1–${MAX_CATALOG_BATCH} distinct Products and recover any pending batch first.`
        );
        return false;
      }
      const admittedAuthority = authority.current;
      if (admittedAuthority?.identity !== identity) return false;
      const current = () => authority.current === admittedAuthority;
      let accepted = false;
      running.current = true;
      setBusy(true);
      setError(null);
      try {
        await withProductWriteLock(session, async () => {
          if (!current()) throw new Error(CATALOG_RECOVERY_UNAVAILABLE);
          let saved = driver.read();
          if (JSON.stringify(saved) !== JSON.stringify(batch))
            throw new Error(
              'Catalog recovery changed in another tab. Reload the current catalog.'
            );
          if (request) {
            if (firstPending(saved))
              throw new Error(CATALOG_RECOVERY_UNAVAILABLE);
            if (pendingEditorWrites(session, new Set(request.ids)))
              throw new Error(
                'A selected Product has an unresolved editor write. Recover it in its original editor first.'
              );
            const next = beginCatalogBatch(
              session,
              session.locale,
              request.operation,
              request.ids,
              saved
            );
            driver.write(next, saved);
            accepted = true;
            saved = next;
            setProjection({ identity, batch: next });
          }
          if (!saved || !firstPending(saved)) return;
          const unknown = await resumeCatalogBatch(
            driver,
            saved,
            (record, item) => sendCatalogItem(session, record, item),
            current,
            (record) => {
              if (current()) setProjection({ identity, batch: record });
            }
          );
          if (current()) {
            setError(unknown);
            reload();
          }
        });
      } catch (cause) {
        if (current()) {
          try {
            setProjection({ identity, batch: driver.read() });
          } catch {
            setProjection(null);
          }
          setError(
            cause instanceof Error
              ? cause.message
              : CATALOG_RECOVERY_UNAVAILABLE
          );
        }
      } finally {
        running.current = false;
        if (authority.current) setBusy(false);
      }
      return accepted;
    },
    [driver, session, identity, ready, batch, reload]
  );
  const start = useCallback(
    (operation: CatalogOperation, ids: string[]) => run({ operation, ids }),
    [run]
  );
  const resume = useCallback(() => run(null), [run]);
  return {
    batch,
    busy,
    error,
    ready: ready && !!driver,
    blocked: !ready || !driver || busy || !!firstPending(batch),
    start,
    resume,
    restore
  };
}
