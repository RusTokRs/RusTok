/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import type { ReactNode } from "react";
import { ModuleGuard } from "@/app/providers/module-guard";

export default function ShopLayout({ children }: { children: ReactNode }) {
  return <ModuleGuard slug={["commerce", "product"]}>{children}</ModuleGuard>;
}
