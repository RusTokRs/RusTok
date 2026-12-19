'use client';

import {
  CartPromotionsTemplate,
  CheckoutReconciliationTemplate,
  OrderChangesTemplate,
  ReturnDecisionsTemplate,
  ShippingProfilesTemplate,
  type GqlOpts
} from '@rustok/commerce-admin';
import type { ComponentType } from 'react';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';

function CommerceWorkspace({
  Template
}: {
  Template: ComponentType<{ opts: GqlOpts }>;
}) {
  const { scope, graphqlScope, loading } = useDashboardSessionScope();
  if (loading) return <p role='status'>Loading…</p>;
  if (!graphqlScope) return <p role='alert'>Sign in to continue.</p>;
  return <Template key={scope?.key} opts={graphqlScope} />;
}

export function ShippingProfilesClient() {
  return <CommerceWorkspace Template={ShippingProfilesTemplate} />;
}

export function CartPromotionsClient() {
  return <CommerceWorkspace Template={CartPromotionsTemplate} />;
}

export function OrderChangesClient() {
  return <CommerceWorkspace Template={OrderChangesTemplate} />;
}

export function ReturnDecisionsClient() {
  return <CommerceWorkspace Template={ReturnDecisionsTemplate} />;
}

export function CheckoutReconciliationClient() {
  return <CommerceWorkspace Template={CheckoutReconciliationTemplate} />;
}
