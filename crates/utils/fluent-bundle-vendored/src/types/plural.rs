use icu_locale::Locale;
use icu_plurals::provider::{Baked, PluralsCardinalV1, PluralsOrdinalV1};
use icu_plurals::{PluralRules as IcuPluralRules, PluralRulesPreferences};
use icu_provider::marker::DataMarker;
use icu_provider::{DataIdentifierBorrowed, DataProvider, DataRequest};
use intl_memoizer::Memoizable;
use unic_langid::LanguageIdentifier;

use crate::types::FluentNumberType;

pub struct PluralRules(pub IcuPluralRules);

// Probe the same baked provider and marker fallback policy used by PluralRules.
// ICU4X's root ("und") data is a valid fallback, but Fluent historically falls
// back to English when a locale has no plural data. Preserve that contract.
fn uses_unknown_fallback<M>(preferences: &PluralRulesPreferences) -> bool
where
    M: DataMarker,
    Baked: DataProvider<M>,
{
    let locale = M::INFO.make_locale(preferences.locale_preferences);
    let request = DataRequest {
        id: DataIdentifierBorrowed::for_locale(&locale),
        ..Default::default()
    };
    let provider = Baked;

    match <Baked as DataProvider<M>>::load(&provider, request) {
        Ok(response) => response
            .metadata
            .locale
            .is_some_and(|resolved| resolved.is_unknown()),
        Err(_) => true,
    }
}

impl Memoizable for PluralRules {
    type Args = (FluentNumberType,);
    type Error = &'static str;

    fn construct(lang: LanguageIdentifier, args: Self::Args) -> Result<Self, Self::Error> {
        let locale_tag = lang.to_string();
        let locale: Locale = locale_tag
            .parse()
            .map_err(|_| "Invalid locale for ICU4X plural rules")?;
        let preferences: PluralRulesPreferences = locale.into();

        let falls_back_to_root = match args.0 {
            FluentNumberType::Cardinal => {
                uses_unknown_fallback::<PluralsCardinalV1>(&preferences)
            }
            FluentNumberType::Ordinal => {
                uses_unknown_fallback::<PluralsOrdinalV1>(&preferences)
            }
        };

        // Do not let ICU's generic "und" rules replace Fluent's established
        // English fallback for unknown locales.
        let preferences = if locale_tag == "und" || falls_back_to_root {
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
