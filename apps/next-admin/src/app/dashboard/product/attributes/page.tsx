import { getLocale } from '@rustok/next-fluent/server';
import { PageContainer } from '@/widgets/app-shell';
import {
  AttributesPage,
  ATTRIBUTE_DEFINITION_INTENT_QUERY_KEY
} from '@rustok/product-admin';
export const metadata = {
  title: 'RusTok Admin: Attributes'
};

export default async function Page({
  searchParams
}: {
  searchParams: Promise<Record<string, string | string[] | undefined>>;
}) {
  const query = await searchParams;
  const selected = query.attribute_id;
  const attributeId = typeof selected === 'string' ? selected : null;
  const selectedOption = query.option_id;
  const optionId = typeof selectedOption === 'string' ? selectedOption : null;
  const invalidSelection =
    Array.isArray(selected) ||
    Array.isArray(selectedOption) ||
    (attributeId === null &&
      (selectedOption !== undefined ||
        query[ATTRIBUTE_DEFINITION_INTENT_QUERY_KEY] !== undefined));
  const locale = await getLocale();
  return (
    <PageContainer
      pageTitle='Product Attributes'
      pageDescription='Configure custom attributes, option lists, and category schemas.'
    >
      <AttributesPage
        locale={locale}
        attributeId={attributeId}
        optionId={optionId}
        invalidSelection={invalidSelection}
      />
    </PageContainer>
  );
}
