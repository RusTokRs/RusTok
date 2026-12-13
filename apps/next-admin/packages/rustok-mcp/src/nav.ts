import type { NavItem } from '@/types';

export const mcpAdminCapability = 'mcp.manage';

export const mcpAdminNavItems: NavItem[] = [
  {
    title: 'MCP',
    url: '/dashboard/mcp',
    group: 'management',
    icon: 'settings',
    access: { capability: mcpAdminCapability }
  }
];
