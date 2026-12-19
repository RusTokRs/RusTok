import { renderSectionIndex, sectionIndexMetadata, type IndexProps } from "@/features/section-home/render";

export async function generateMetadata({ params }: IndexProps) {
  return sectionIndexMetadata((await params).locale, "modules/forum", "forum");
}

export default async function Page({ params, searchParams }: IndexProps) {
  return renderSectionIndex((await params).locale, "modules/forum", await searchParams, {
    legacySection: "forum",
  });
}
