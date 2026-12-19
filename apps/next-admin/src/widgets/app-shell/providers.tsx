'use client';
import React, { useState } from 'react';
import { SessionProvider } from 'next-auth/react';
import type { Session } from 'next-auth';
import {
  DashboardDocumentScope,
  dashboardSessionScope
} from '@/shared/hooks/use-dashboard-session-scope';
import { ActiveThemeProvider } from '@/shared/lib/themes/active-theme';

export default function Providers({
  activeThemeValue,
  session,
  children
}: {
  activeThemeValue: string;
  session: Session | null;
  children: React.ReactNode;
}) {
  // RSC navigation and Auth.js can both report a new account. Only a
  // fresh document can choose a different authority for dashboard actions.
  const [documentScope] = useState(() => dashboardSessionScope(session?.user));
  return (
    <ActiveThemeProvider initialTheme={activeThemeValue}>
      <SessionProvider session={session}>
        <DashboardDocumentScope value={documentScope}>
          {children}
        </DashboardDocumentScope>
      </SessionProvider>
    </ActiveThemeProvider>
  );
}
