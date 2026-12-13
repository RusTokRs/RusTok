import { ModuleGuard } from '@/app/providers/module-guard';

export default function BundlesLayout({
  children
}: {
  children: React.ReactNode;
}) {
  return <ModuleGuard slug='product_bundles'>{children}</ModuleGuard>;
}
