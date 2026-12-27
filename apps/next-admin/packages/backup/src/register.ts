import { registerAdminModule } from '@/modules/registry';

registerAdminModule({
  id: 'backup',
  name: 'Backup',
  navItems: [
    {
      title: 'Backup',
      url: '/dashboard/backup',
      i18nKey: 'backup',
      group: 'management',
      icon: 'settings',
      access: { role: 'admin' }
    }
  ]
});
