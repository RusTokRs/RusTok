import { ModuleGuard } from '@/app/providers/module-guard';
import { ModuleUnavailable } from '@/shared/ui/module-unavailable';

export default function IggyConnectorLayout({
  children
}: {
  children: React.ReactNode;
}) {
  return (
    <ModuleGuard
      slug='events'
      fallback={
        <ModuleUnavailable
          title='Events is unavailable'
          description='Iggy Connector settings require the Events capability.'
        />
      }
    >
      {children}
    </ModuleGuard>
  );
}
