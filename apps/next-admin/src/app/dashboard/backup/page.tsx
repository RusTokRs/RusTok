import { PageContainer } from '@/widgets/app-shell';
import { BackupPage } from '@rustok/backup-admin';

export const metadata = { title: 'Dashboard: Backup' };

export default function Page() {
  return (
    <PageContainer scrollable>
      <BackupPage />
    </PageContainer>
  );
}
