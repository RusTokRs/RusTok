// Admin modules register their nav through module-owned package entrypoints.
// Host shell code should not import business UI feature folders directly.
import '@rustok/ai-admin';
import '@rustok/auth-admin/register';
import '@rustok/blog-admin';
import '@rustok/backup-admin/register';
import '@rustok/cache-admin/register';
import '@rustok/commerce-admin';
import '@rustok/email-admin';
import '@rustok/events-admin/register';
import '@rustok/forum-admin';
import '@rustok/forms-admin';
import '@rustok/iggy-connector-admin';
import '@rustok/rbac-admin';
import '@rustok/pricing-admin';
import '@rustok/product-admin';
import '@rustok/brand-admin/register';
import '@rustok/digital-key-admin/register';
import '@rustok/product-bundles-admin/register';
import '@rustok/product-relations-admin/register';
import '@rustok/mcp-admin/register';
import '@rustok/media-admin';
import '@rustok/pages-admin';
import '@rustok/search-admin';
import '@rustok/tenant-admin/register';
import '@rustok/translation-admin';
import '@rustok/automation-admin';
import '@rustok/workflow-admin';
import '@rustok/seo-admin/register';

export type {
  AdminModule,
  AdminSlot,
  AdminRenderContext,
  AdminComponentRegistration
} from './types';
export {
  registerAdminModule,
  registerAdminComponent,
  getAdminModules,
  getAdminNavItems,
  getAdminComponentsForSlot
} from './registry';
