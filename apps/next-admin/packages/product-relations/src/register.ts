import { registerAdminModule } from '@/modules/registry';
import { navItems } from './nav';

registerAdminModule({
  id: 'product_relations',
  name: 'Product Relations',
  navItems
});
