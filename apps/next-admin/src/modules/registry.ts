import type {
  AdminComponentRegistration,
  AdminModule,
  AdminSlot
} from './types';
import type { NavItem } from '@/types';

const moduleRegistry = new Map<string, AdminModule>();
const capabilityNavRegistry = new Map<string, NavItem[]>();
const componentRegistry = new Map<string, AdminComponentRegistration>();

function attachModuleSlug(items: NavItem[], moduleSlug: string): NavItem[] {
  return items.map((item) => ({
    ...item,
    moduleSlug: item.moduleSlug ?? moduleSlug,
    items: item.items ? attachModuleSlug(item.items, moduleSlug) : item.items
  }));
}

export function normalizeAdminSlot(slot: string): AdminSlot | string {
  switch (slot) {
    case 'dashboard_metric':
      return 'dashboard:metric';
    case 'dashboard_section':
      return 'dashboard:section';
    case 'header_actions':
      return 'header:actions';
    case 'sidebar_footer':
      return 'sidebar:footer';
    default:
      return slot;
  }
}

export function registerAdminComponent(component: AdminComponentRegistration) {
  componentRegistry.set(component.id, {
    ...component,
    slot: normalizeAdminSlot(component.slot) as AdminSlot
  });
}

export function registerAdminModule(module: AdminModule) {
  moduleRegistry.set(module.id, {
    ...module,
    navItems: attachModuleSlug(module.navItems, module.id)
  });

  if (module.components) {
    for (const comp of module.components) {
      registerAdminComponent({
        ...comp,
        moduleSlug: comp.moduleSlug ?? module.id
      });
    }
  }
}

export function getAdminModules(): AdminModule[] {
  return Array.from(moduleRegistry.values());
}

export function registerAdminCapabilityNav(
  capability: string,
  navItems: NavItem[]
) {
  capabilityNavRegistry.set(
    capability,
    navItems.map((item) => ({
      ...item,
      access: { ...item.access, capability }
    }))
  );
}

export function getAdminNavItems(): NavItem[] {
  return [
    ...Array.from(moduleRegistry.values()).flatMap((m) => m.navItems),
    ...Array.from(capabilityNavRegistry.values()).flat()
  ];
}

export function getAdminComponentsForSlot(
  slot: AdminSlot | string,
  enabledModules?: Iterable<string>
): AdminComponentRegistration[] {
  const normalizedTarget = normalizeAdminSlot(slot);
  const enabled = enabledModules === undefined ? null : new Set(enabledModules);

  return Array.from(componentRegistry.values())
    .filter((comp) => {
      if (normalizeAdminSlot(comp.slot) !== normalizedTarget) return false;
      if (!comp.moduleSlug) return true;
      if (enabled === null) return false; // fail-closed if module availability unknown
      return enabled.has(comp.moduleSlug);
    })
    .sort((a, b) => (a.order ?? 50) - (b.order ?? 50));
}
