/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

import Link from "@/shared/locale/shopper-navigation";
import { CheckCircle2 } from "lucide-react";

interface CheckoutReceiptProps {
  order: { id: string; status: string; totalAmount: string; currencyCode: string };
  /** Already resolved from Payment's observation; absence means the module isn't presented. */
  paymentStatus?: string;
  links: Array<{ href: string; label: string }>;
  labels: {
    title: string;
    orderId: string;
    orderStatus: string;
    total: string;
    paymentStatus: string;
  };
}

export function CheckoutReceipt({ order, paymentStatus, links, labels }: CheckoutReceiptProps) {
  return (
    <article className="mx-auto max-w-3xl px-4 py-10 sm:px-6 sm:py-16">
      <div className="rounded-2xl border border-border bg-card p-5 sm:p-8">
        <header className="flex items-center gap-3 border-b border-border pb-5">
          <CheckCircle2 aria-hidden="true" className="size-7 shrink-0 text-primary" />
          <h1 className="text-2xl font-bold text-foreground sm:text-3xl">{labels.title}</h1>
        </header>
        <dl className="mt-5 grid gap-5 sm:grid-cols-2">
          <div className="min-w-0">
            <dt className="text-sm text-muted-foreground">{labels.orderId}</dt>
            <dd className="break-all font-mono text-sm text-foreground">{order.id}</dd>
          </div>
          <div>
            <dt className="text-sm text-muted-foreground">{labels.orderStatus}</dt>
            <dd className="text-foreground">{order.status}</dd>
          </div>
          <div>
            <dt className="text-sm text-muted-foreground">{labels.total}</dt>
            <dd className="font-semibold tabular-nums text-foreground">{order.totalAmount} {order.currencyCode}</dd>
          </div>
          {paymentStatus && (
            <div>
              <dt className="text-sm text-muted-foreground">{labels.paymentStatus}</dt>
              <dd className="text-foreground">{paymentStatus}</dd>
            </div>
          )}
        </dl>
        <div className="mt-6 flex flex-wrap gap-3 border-t border-border pt-5">
          {links.map((link, index) => (
            <Link key={link.href} href={link.href}
              className={index === 0
                ? "inline-flex min-h-11 items-center rounded-lg bg-primary px-4 text-sm font-semibold text-primary-foreground hover:bg-primary/90"
                : "inline-flex min-h-11 items-center rounded-lg border border-border px-4 text-sm font-semibold text-foreground hover:bg-accent"}>
              {link.label}
            </Link>
          ))}
        </div>
      </div>
    </article>
  );
}
