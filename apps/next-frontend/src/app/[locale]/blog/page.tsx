import { BlogListingView } from "@rustok/blog-frontend";
import { renderSectionIndex, sectionIndexMetadata, type IndexProps } from "@/features/section-home/render";

export async function generateMetadata({ params }: IndexProps) {
  return sectionIndexMetadata((await params).locale, "blog", "blog");
}

export default async function Page({ params, searchParams }: IndexProps) {
  return renderSectionIndex((await params).locale, "blog", await searchParams, {
    legacySection: "blog",
    blogArchiveView: BlogListingView,
  });
}
