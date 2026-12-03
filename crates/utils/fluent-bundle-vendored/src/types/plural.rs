use fluent_langneg::{negotiate_languages, NegotiationStrategy};
use intl_memoizer::Memoizable;
use intl_pluralrules::{PluralRuleType, PluralRules as IntlPluralRules};
use unic_langid::LanguageIdentifier;

pub struct PluralRules(pub IntlPluralRules);

impl Memoizable for PluralRules {
    type Args = (PluralRuleType,);
    type Error = &'static str;
    fn construct(lang: LanguageIdentifier, args: Self::Args) -> Result<Self, Self::Error> {
        let default_lang: LanguageIdentifier = "en"
            .parse()
            .map_err(|_| "Invalid built-in default locale for plural rules")?;
        let requested_locales = [lang];
        let available_locales = IntlPluralRules::get_locales(args.0);
        let negotiated = negotiate_languages(
            &requested_locales,
            &available_locales,
            Some(&default_lang),
            NegotiationStrategy::Lookup,
        );
        let pr_lang = negotiated
            .first()
            .copied()
            .ok_or("No available locale for plural rules")?
            .clone();
        Ok(Self(IntlPluralRules::create(pr_lang, args.0)?))
    }
}
