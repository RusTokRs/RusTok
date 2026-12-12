'use client';

import { useEffect, useState } from 'react';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { loadActorName } from './accounting-api';

export function ActorName({ id }: { id: string }) {
  const { scope, graphqlScope } = useDashboardSessionScope();
  const key = scope ? `${scope.key}:${id}` : null;
  const [loaded, setLoaded] = useState<{ key: string; name: string | null }>();

  useEffect(() => {
    if (!scope || !graphqlScope || !key) return;
    let active = true;
    loadActorName(graphqlScope, id, id === scope.actorId).then(
      (name) => {
        if (active) setLoaded({ key, name });
      },
      () => {
        if (active) setLoaded({ key, name: null });
      }
    );
    return () => {
      active = false;
    };
  }, [graphqlScope, id, key, scope]);

  const name = loaded?.key === key ? loaded?.name : null;
  return (
    <span className='break-all' title={name ? id : undefined}>
      {name || id}
    </span>
  );
}

export function ActorDetails({
  id,
  label,
  unknown
}: {
  id: string | null;
  label: string;
  unknown: string;
}) {
  const [opened, setOpened] = useState(false);
  if (!id)
    return (
      <span className='text-muted-foreground'>
        {label} · {unknown}
      </span>
    );
  return (
    <details
      onToggle={(event) => {
        if (event.currentTarget.open) setOpened(true);
      }}
    >
      <summary className='cursor-pointer'>{label}</summary>
      {opened && <ActorName id={id} />}
    </details>
  );
}
