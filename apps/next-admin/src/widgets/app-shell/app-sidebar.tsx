'use client';
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger
} from '@/shared/ui/shadcn/collapsible';
import {
  Sidebar,
  SidebarContent,
  SidebarFooter,
  SidebarGroup,
  SidebarGroupLabel,
  SidebarHeader,
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
  SidebarMenuSub,
  SidebarMenuSubButton,
  SidebarMenuSubItem,
  SidebarRail
} from '@/shared/ui/shadcn/sidebar';
import { AccountMenu } from './account-menu';
import { getNavLabel, navItems } from '@/shared/config/nav-config';
import { useFilteredNavItems } from '@/shared/hooks/use-nav';
import { IconChevronRight } from '@tabler/icons-react';
import { useTranslations } from '@rustok/next-fluent/client';
import Link from 'next/link';
import { usePathname } from 'next/navigation';
import * as React from 'react';
import { Icons } from '@/shared/ui/icons';
import { OrgSwitcher } from './org-switcher';
import type { NavGroupKey, NavItem } from '@/shared/types';

type SidebarNavGroup = {
  key: NavGroupKey;
  items: NavItem[];
};

const NAV_GROUP_ORDER: NavGroupKey[] = [
  'overview',
  'management',
  'modulePlugins',
  'account'
];

function isHrefActive(pathname: string, href: string) {
  if (!href || href === '#') return false;
  return pathname === href || pathname.startsWith(`${href}/`);
}

function isNavItemActive(pathname: string, item: NavItem): boolean {
  return (
    isHrefActive(pathname, item.url) ||
    item.items?.some((subItem) => isNavItemActive(pathname, subItem)) ||
    false
  );
}

function groupSidebarItems(items: NavItem[]): SidebarNavGroup[] {
  const grouped = new Map<NavGroupKey, NavItem[]>();

  items.forEach((item) => {
    const groupKey: NavGroupKey =
      item.group ?? (item.moduleSlug ? 'modulePlugins' : 'management');
    grouped.set(groupKey, [...(grouped.get(groupKey) ?? []), item]);
  });

  return NAV_GROUP_ORDER.map((key) => ({
    key,
    items: grouped.get(key) ?? []
  })).filter((group) => group.items.length > 0);
}

export default function AppSidebar() {
  const pathname = usePathname();
  const tNav = useTranslations('app.nav');
  const filteredItems = useFilteredNavItems(navItems);
  const navGroups = React.useMemo(
    () => groupSidebarItems(filteredItems),
    [filteredItems]
  );

  return (
    <Sidebar collapsible='icon'>
      <SidebarHeader>
        <OrgSwitcher />
      </SidebarHeader>
      <SidebarContent className='overflow-x-hidden'>
        {navGroups.map((group) => (
          <SidebarGroup key={group.key}>
            <SidebarGroupLabel>{tNav(`group.${group.key}`)}</SidebarGroupLabel>
            <SidebarMenu>
              {group.items.map((item) => {
                const Icon = item.icon ? Icons[item.icon] : Icons.logo;
                const itemActive = isNavItemActive(pathname, item);
                const itemLabel = getNavLabel(tNav, item);
                return item?.items && item?.items?.length > 0 ? (
                  <Collapsible
                    key={item.title}
                    asChild
                    defaultOpen={item.isActive || itemActive}
                    className='group/collapsible'
                  >
                    <SidebarMenuItem>
                      <CollapsibleTrigger asChild>
                        <SidebarMenuButton
                          tooltip={itemLabel}
                          isActive={itemActive}
                        >
                          {item.icon && <Icon />}
                          <span>{itemLabel}</span>
                          <IconChevronRight className='ml-auto transition-transform duration-200 group-data-[state=open]/collapsible:rotate-90' />
                        </SidebarMenuButton>
                      </CollapsibleTrigger>
                      <CollapsibleContent>
                        <SidebarMenuSub>
                          {item.items?.map((subItem) => (
                            <SidebarMenuSubItem key={subItem.title}>
                              <SidebarMenuSubButton
                                asChild
                                isActive={isNavItemActive(pathname, subItem)}
                              >
                                <Link href={subItem.url}>
                                  <span>{getNavLabel(tNav, subItem)}</span>
                                </Link>
                              </SidebarMenuSubButton>
                            </SidebarMenuSubItem>
                          ))}
                        </SidebarMenuSub>
                      </CollapsibleContent>
                    </SidebarMenuItem>
                  </Collapsible>
                ) : (
                  <SidebarMenuItem key={item.title}>
                    <SidebarMenuButton
                      asChild
                      tooltip={itemLabel}
                      isActive={itemActive}
                    >
                      <Link href={item.url}>
                        <Icon />
                        <span>{itemLabel}</span>
                      </Link>
                    </SidebarMenuButton>
                  </SidebarMenuItem>
                );
              })}
            </SidebarMenu>
          </SidebarGroup>
        ))}
      </SidebarContent>
      <SidebarFooter>
        <SidebarMenu>
          <SidebarMenuItem>
            <AccountMenu placement='sidebar' />
          </SidebarMenuItem>
        </SidebarMenu>
      </SidebarFooter>
      <SidebarRail />
    </Sidebar>
  );
}
