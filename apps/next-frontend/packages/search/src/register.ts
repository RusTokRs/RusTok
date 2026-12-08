import { createElement, type ComponentType } from 'react';
import {
  registerStorefrontModule,
  type StorefrontRenderContext
} from '@/modules/registry';

type SearchHomeContext = Pick<
  StorefrontRenderContext,
  'locale' | 'enabledModules' | 'tenantSlug'
>;

// Search owns the slot descriptor. The host can supply a composition that
// injects another owner's catalog filters without redeclaring this entry.
export function registerSearchHomeSection(
  Section: ComponentType<SearchHomeContext>
) {
  registerStorefrontModule({
    id: 'search-catalog',
    moduleSlug: 'search',
    slot: 'home:afterHero',
    order: 30,
    render: ({ locale, enabledModules, tenantSlug }) =>
      createElement(Section, { locale, enabledModules, tenantSlug })
  });
}
