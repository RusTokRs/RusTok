import type { Icons } from '@/shared/ui/icons';
import type { AppMessages } from '@/types/i18n';

export interface PermissionCheck {
  permission?: string;
  /** Owner-issued navigation capability, not a local authorization decision. */
  capability?: string;
  plan?: string;
  feature?: string;
  role?: string;
  requireOrg?: boolean;
}

export type NavGroupKey =
  'overview' | 'management' | 'modulePlugins' | 'account';

type NavMessage = keyof AppMessages & `app.nav.${string}`;

/** Owner-registered navigation labels must be defined without variables. */
export type NavLabelKey = keyof {
  [
    Key in NavMessage as AppMessages[Key] extends Record<string, never>
      ? Key extends `app.nav.${infer Label}`
        ? Label
        : never
      : never
  ]: AppMessages[Key];
};

export interface NavItem {
  title: string;
  url: string;
  i18nKey?: NavLabelKey;
  group?: NavGroupKey;
  moduleSlug?: string;
  disabled?: boolean;
  external?: boolean;
  shortcut?: [string, string];
  icon?: keyof typeof Icons;
  label?: string;
  description?: string;
  isActive?: boolean;
  items?: NavItem[];
  access?: PermissionCheck;
}
