use icu_locale::Locale;
use icu_plurals::{PluralRules as IcuPluralRules, PluralRulesPreferences};
use intl_memoizer::Memoizable;
use unic_langid::LanguageIdentifier;

use crate::types::FluentNumberType;

pub struct PluralRules(pub IcuPluralRules);


impl Memoizable for PluralRules {
    type Args = (FluentNumberType,);
    type Error = &'static str;

    fn construct(lang: LanguageIdentifier, args: Self::Args) -> Result<Self, Self::Error> {
        let locale_tag = lang.to_string();
        let locale: Locale = locale_tag
            .parse()
            .map_err(|_| "Invalid locale for ICU4X plural rules")?;
        let preferences: PluralRulesPreferences = locale.into();

        // ICU4X deliberately uses root ("und") plural data for languages
        // whose CLDR rule is simply "other" (for example Japanese). That is
        // valid locale data, not evidence that the requested locale is unknown.
        // Preserve Fluent's English fallback only for an explicit und locale.
        let preferences = if locale_tag.split('-').next() == Some("und") {
            let english: Locale = "en"
                .parse()
                .map_err(|_| "Invalid built-in English locale for plural rules")?;
            english.into()
        } else {
            preferences
        };

        let rules = match args.0 {
            FluentNumberType::Cardinal => IcuPluralRules::try_new_cardinal(preferences),
            FluentNumberType::Ordinal => IcuPluralRules::try_new_ordinal(preferences),
        };
        rules
            .map(Self)
            .map_err(|_| "ICU4X plural rules data is unavailable")
    }
}
