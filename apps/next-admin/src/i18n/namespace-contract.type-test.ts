import { useTranslations } from '@rustok/next-fluent/client';
import { getTranslations } from '@rustok/next-fluent/server';
import type { NavLabelKey } from '@/shared/types';

type Rejects<Actual, Allowed> = Actual extends Allowed ? false : true;

function assertType<T extends true>(proof: T) {
  return proof;
}

/** Compile-only coverage; the application does not import these functions. */
export function useNamespaceTypeContract() {
  const blog = useTranslations('blog');
  const table = useTranslations('data-table');
  const navigation = useTranslations('app.nav');
  const root = useTranslations();
  blog('table.filterTitle');
  table('range', { from: 1, to: 20, total: 100 });
  table.plain('range', { from: 1, to: 20, total: 100 });
  navigation('translation.title');
  root('blog.table.filterTitle');

  type BlogKey = Parameters<typeof blog>[0];
  type TableKey = Parameters<typeof table>[0];
  type RangeArgs = Parameters<typeof table<'range'>>;
  type RootKey = Parameters<typeof root>[0];
  assertType<Rejects<'rbac-edit-dialog-title', BlogKey>>(true);
  assertType<Rejects<'not-a-real-message', TableKey>>(true);
  assertType<Rejects<['range'], RangeArgs>>(true);
  assertType<Rejects<'not-a-real-message', RootKey>>(true);
  assertType<Rejects<'range', NavLabelKey>>(true);
}

export async function verifyServerNamespaceTypeContract() {
  const table = await getTranslations('data.table');
  table('range', { from: 1, to: 20, total: 100 });

  type RangeArgs = Parameters<typeof table<'range'>>;
  type TableKey = Parameters<typeof table>[0];
  assertType<Rejects<'users.create.invalid', TableKey>>(true);
  assertType<
    Rejects<['range', { from: {}; to: number; total: number }], RangeArgs>
  >(true);
}
