import { registerAdminModule } from '@/modules/registry';
import { workflowNavItems } from './nav';

registerAdminModule({
  id: 'workflow',
  name: 'Workflows',
  navItems: workflowNavItems
});

export { workflowNavItems } from './nav';
export {
  default as WorkflowsPage,
  default as WorkflowsAdminPage
} from './pages/workflows-page';
export { default as WorkflowDetailPage } from './pages/workflow-detail-page';
export { ExecutionHistory } from './components/execution-history';
export * from './api/workflows';
