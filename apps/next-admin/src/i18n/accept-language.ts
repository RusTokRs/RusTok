// The reusable HTTP parser lives in the independently versioned next-fluent
// package. Host locale precedence and allowlist policy stay in config.ts.
export {
  MAX_ACCEPT_LANGUAGE_LEN,
  MAX_ACCEPT_LANGUAGE_RANGES,
  parseAcceptLanguage,
  acceptedLanguageRanges,
  type AcceptLanguagePreference,
} from '@rustok/next-fluent/utils';
