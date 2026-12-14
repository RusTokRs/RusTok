import { notFound } from "next/navigation";
import type { ReactNode } from "react";
import {
  fetchEnabledModules,
  getStorefrontTenantSlug,
} from "@/shared/api/modules";
import { ModulePolicyError } from "./module-policy-error";

export async function ModuleGuard({
  slug,
  children,
  fallback,
}: {
  slug: string | readonly string[];
  children: ReactNode;
  fallback?: ReactNode;
}) {
  const tenantSlug = getStorefrontTenantSlug();
  let enabledModules: string[];

  try {
    enabledModules = await fetchEnabledModules(tenantSlug);
  } catch {
    return <ModulePolicyError />;
  }

  const required = typeof slug === "string" ? [slug] : slug;
  if (!required.every((module) => enabledModules.includes(module))) {
    if (fallback) {
      return <>{fallback}</>;
    }
    notFound();
  }

  return <>{children}</>;
}
