import { registerAdminModule } from '@/modules/registry';

import { eventsNavItems } from './nav';

registerAdminModule({
  id: 'events',
  name: 'Events',
  navItems: eventsNavItems
});
