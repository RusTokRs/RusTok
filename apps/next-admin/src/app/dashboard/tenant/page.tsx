import { TenantWorkspace } from '@rustok/tenant-admin';
import { PageContainer } from '@/widgets/app-shell';

export default function Page() {
  return (
    <PageContainer scrollable>
      <TenantWorkspace />
    </PageContainer>
  );
}
