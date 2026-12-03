import { auth } from '@/auth';
import { PageContainer } from '@/widgets/app-shell';
import { RolesPage } from '@rustok/rbac-admin';
import { redirect } from 'next/navigation';

export const metadata = {
  title: 'Dashboard: Roles & Permissions'
};

export default async function Page() {
  const session = await auth();
  // Auth.js establishes identity only. The client observes the owner RBAC
  // gate through the same-origin BFF, which holds the HttpOnly credentials.
  if (!session?.user?.id) redirect('/auth/sign-in');

  return (
    <PageContainer
      scrollable
      pageTitle='Roles & Permissions'
      pageDescription='Platform roles and their permission sets'
    >
      <RolesPage />
    </PageContainer>
  );
}
