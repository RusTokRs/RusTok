import { registerAdminModule } from '@/modules/registry';
import { pagesNavItems } from './nav';

registerAdminModule({
  id: 'pages',
  name: 'Pages',
  navItems: pagesNavItems
});

export { pagesNavItems } from './nav';
export {
  default as PagesPage,
  default as PagesAdminPage
} from './pages/pages-page';
export { PageActions } from './components/page-actions';
export * from './api/pages';
export { default as PagesHomepagesPage } from './pages/homepages-page';
