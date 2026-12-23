import { registerAdminModule } from '@/modules/registry';
import { automationNavItems } from './nav';

registerAdminModule({
  id: 'automation',
  name: 'Automation',
  navItems: automationNavItems
});

export { automationNavItems } from './nav';
export { default as AutomationPage } from './pages/automation-page';
export { default as WorkflowFormPage } from './pages/workflow-form-page';
