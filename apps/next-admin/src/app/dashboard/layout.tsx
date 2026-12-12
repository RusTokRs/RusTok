import { EnabledModulesProvider } from '@/app/providers/enabled-modules-provider';
import { RbacReadAccessProvider } from '@/shared/lib/rbac-read-access';
import { AppSidebar, Header, InfoSidebar } from '@/widgets/app-shell';
import { KBar } from '@/widgets/command-palette';
import { InfobarProvider } from '@/shared/ui/shadcn/infobar';
import { SidebarInset, SidebarProvider } from '@/shared/ui/shadcn/sidebar';
import type { Metadata } from 'next';
import { cookies } from 'next/headers';
import { redirect } from 'next/navigation';
import { auth } from '@/auth';
import { UsersAccessProvider } from '@rustok/auth-admin';
import { McpAdminAccessProvider } from '@rustok/mcp-admin/access';

export const metadata: Metadata = {
  title: 'RusTok Admin',
  description: 'RusTok administration console'
};

export default async function DashboardLayout({
  children
}: {
  children: React.ReactNode;
}) {
  const session = await auth();
  if (session?.user.emailVerificationRequired) {
    redirect('/verify-email');
  }

  const cookieStore = await cookies();
  const defaultOpen = cookieStore.get('sidebar_state')?.value === 'true';

  return (
    <EnabledModulesProvider>
      <RbacReadAccessProvider>
        <UsersAccessProvider>
          <McpAdminAccessProvider>
            <KBar>
              <SidebarProvider defaultOpen={defaultOpen}>
                <InfobarProvider defaultOpen={false}>
                  <AppSidebar />
                  <SidebarInset>
                    <Header />
                    {children}
                  </SidebarInset>
                  <InfoSidebar side='right' />
                </InfobarProvider>
              </SidebarProvider>
            </KBar>
          </McpAdminAccessProvider>
        </UsersAccessProvider>
      </RbacReadAccessProvider>
    </EnabledModulesProvider>
  );
}
