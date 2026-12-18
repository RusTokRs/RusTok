import { resolveStorefrontWebBinding } from "@/shared/storefront/web-binding";
import { forwardStorefrontWebGraphql } from "@/shared/storefront/web-graphql";

export const runtime = "nodejs";

export async function POST(request: Request) {
  const headers = { "Cache-Control": "private, no-store" };
  let binding;
  try {
    binding = resolveStorefrontWebBinding(request.headers.get("host"));
  } catch {
    return new Response(null, { status: 421, headers });
  }
  if (!binding) return new Response(null, { status: 404, headers });
  return forwardStorefrontWebGraphql(request, binding);
}
