import { renderSectionIndex, type IndexProps } from "@/features/section-home/render";

// Published Page Builder and Navigation artifacts use the shared storefront
// entry path. Resolve the channel's admitted Blog index before redirecting;
// do not render another Blog implementation or hardcode a tenant alias.
export default async function Page({ params, searchParams }: IndexProps) {
  return renderSectionIndex((await params).locale, "modules/blog", await searchParams, {
    legacySection: "blog",
  });
}
