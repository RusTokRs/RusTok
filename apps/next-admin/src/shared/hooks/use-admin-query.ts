'use client';

import { useCallback, useEffect, useState } from 'react';

type QueryResult<T> =
  | { status: 'loading' }
  | { status: 'ready'; data: T }
  | { status: 'error'; message: string };

export function useAdminQuery<T>(load: () => Promise<T>) {
  const [revision, setRevision] = useState(0);
  const [settled, setSettled] = useState<{
    load: () => Promise<T>;
    result: QueryResult<T>;
  }>();
  const reload = useCallback(() => setRevision((current) => current + 1), []);

  useEffect(() => {
    let active = true;
    void load().then(
      (data) => {
        if (active) setSettled({ load, result: { status: 'ready', data } });
      },
      (error: unknown) => {
        if (!active) return;
        const message = error instanceof Error ? error.message : 'Request failed';
        setSettled({ load, result: { status: 'error', message } });
      }
    );
    return () => {
      active = false;
    };
  }, [load, revision]);

  const result: QueryResult<T> = settled?.load === load
    ? settled.result
    : { status: 'loading' };
  return { result, reload };
}
