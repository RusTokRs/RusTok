import { ModuleGuard } from '@/app/providers/module-guard';

export default function BackupLayout({
  children
}: {
  children: React.ReactNode;
}) {
  // Core cannot be tenant-disabled. Still refuse a direct route if the
  // current module policy is unknown or has not admitted the composition.
  return <ModuleGuard slug='backup'>{children}</ModuleGuard>;
}
