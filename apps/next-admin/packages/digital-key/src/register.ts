import { registerAdminModule } from '@/modules/registry';

registerAdminModule({
  id: 'digital_key',
  name: 'Digital Keys',
  navItems: [
    {
      title: 'Digital key accounting',
      url: '/dashboard/digital-keys',
      i18nKey: 'digitalKeys',
      group: 'modulePlugins',
      icon: 'product',
      access: { permission: 'accounting:read' }
    }
  ]
});
