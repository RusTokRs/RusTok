import { PageContainer } from '@/widgets/app-shell';
import { IggyConnectorPage } from '@rustok/iggy-connector-admin';

export default function Page() {

  return (
    <PageContainer
      scrollable
      pageTitle='Iggy Connector'
      pageDescription='Choose bundled Iggy or connect to an external deployment.'
    >
      <IggyConnectorPage />
    </PageContainer>
  );
}
