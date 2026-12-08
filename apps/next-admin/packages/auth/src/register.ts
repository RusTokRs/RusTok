import { registerAdminModule } from '@/modules/registry';
import { authNavItems } from './nav';

registerAdminModule({ id: 'auth', name: 'Auth', navItems: authNavItems });
