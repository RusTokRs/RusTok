import { ModuleGuard } from '@/app/providers/module-guard';
import { ModuleUnavailable } from '@/shared/ui/module-unavailable';

export default function AutomationLayout({
  children
}: {
  children: React.ReactNode;
}) {
  return (
    <ModuleGuard
      slug='automation'
      fallback={
        <ModuleUnavailable
          title='Automation module is disabled'
          description='Enable the automation module on the modules page to manage scenarios.'
        />
      }
    >
      <ModuleGuard
        slug='workflow'
        fallback={
          <ModuleUnavailable
            title='Workflow is required'
            description='Enable Workflow to run scenarios.'
          />
        }
      >
        {children}
      </ModuleGuard>
    </ModuleGuard>
  );
}
