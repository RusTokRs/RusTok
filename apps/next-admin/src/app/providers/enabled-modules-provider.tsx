import { EnabledModulesLoader } from './enabled-modules-loader';

export function EnabledModulesProvider({
  children
}: {
  children: React.ReactNode;
}) {
  return (
    <EnabledModulesLoader observationKey={crypto.randomUUID()}>
      {children}
    </EnabledModulesLoader>
  );
}
