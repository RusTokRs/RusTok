import { registerAdminCapabilityNav } from '@/modules/registry';
import { rootTenantCapability } from './capability';

registerAdminCapabilityNav(rootTenantCapability, [
  {
    title: 'Tenants',
    i18nKey: 'tenants',
    url: '/dashboard/tenant',
    icon: 'settings',
    moduleSlug: 'tenant'
  }
]);
