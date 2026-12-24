import { graphqlRequest, type GqlOpts } from './graphql';

export interface EnabledSiteLanguage {
  locale: string;
  name: string;
  nativeName: string;
}

export interface SiteLanguageSelection {
  defaultLocale: string;
  enabledLanguages: EnabledSiteLanguage[];
}

const SITE_LANGUAGES_QUERY = `
  query AdminSiteLanguages {
    currentTenant {
      siteLanguageSelection: tenantLanguageSelection {
        defaultLocale
        enabledLanguages { locale name nativeName }
      }
    }
  }
`;

export async function fetchSiteLanguageSelection(
  options: GqlOpts
): Promise<SiteLanguageSelection> {
  const request = options.graphql ?? graphqlRequest;
  const result = await request<
    undefined,
    { currentTenant: { siteLanguageSelection: SiteLanguageSelection } }
  >(
    SITE_LANGUAGES_QUERY,
    undefined,
    options.token,
    options.tenantSlug,
    options
  );
  const policy = result.currentTenant.siteLanguageSelection;
  if (
    !policy.enabledLanguages.some(
      (entry) => entry.locale === policy.defaultLocale
    )
  ) {
    throw new Error(
      'The site language policy has no enabled default language.'
    );
  }
  return policy;
}
