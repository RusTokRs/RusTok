use std::borrow::Cow;
use std::default::Default;
use std::str::FromStr;

use icu_plurals::{PluralOperands, RawPluralOperands};

use crate::args::FluentArgs;
use crate::resolver::MAX_FORMATTED_BYTES;
use crate::types::FluentValue;

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum FluentNumberType {
    #[default]
    Cardinal,
    Ordinal,
}

impl From<&str> for FluentNumberType {
    fn from(input: &str) -> Self {
        match input {
            "cardinal" => Self::Cardinal,
            "ordinal" => Self::Ordinal,
            _ => Self::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum FluentNumberStyle {
    #[default]
    Decimal,
    Currency,
    Percent,
}

impl From<&str> for FluentNumberStyle {
    fn from(input: &str) -> Self {
        match input {
            "decimal" => Self::Decimal,
            "currency" => Self::Currency,
            "percent" => Self::Percent,
            _ => Self::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum FluentNumberCurrencyDisplayStyle {
    #[default]
    Symbol,
    Code,
    Name,
}

impl From<&str> for FluentNumberCurrencyDisplayStyle {
    fn from(input: &str) -> Self {
        match input {
            "symbol" => Self::Symbol,
            "code" => Self::Code,
            "name" => Self::Name,
            _ => Self::default(),
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct FluentNumberOptions {
    pub r#type: FluentNumberType,
    pub style: FluentNumberStyle,
    pub currency: Option<String>,
    pub currency_display: FluentNumberCurrencyDisplayStyle,
    pub use_grouping: bool,
    pub minimum_integer_digits: Option<usize>,
    pub minimum_fraction_digits: Option<usize>,
    pub maximum_fraction_digits: Option<usize>,
    pub minimum_significant_digits: Option<usize>,
    pub maximum_significant_digits: Option<usize>,
}

impl Default for FluentNumberOptions {
    fn default() -> Self {
        Self {
            r#type: Default::default(),
            style: Default::default(),
            currency: None,
            currency_display: Default::default(),
            use_grouping: true,
            minimum_integer_digits: None,
            minimum_fraction_digits: None,
            maximum_fraction_digits: None,
            minimum_significant_digits: None,
            maximum_significant_digits: None,
        }
    }
}

impl FluentNumberOptions {
    pub fn merge(&mut self, opts: &FluentArgs) {
        for (key, value) in opts.iter() {
            match (key, value) {
                ("type", FluentValue::String(n)) => {
                    self.r#type = n.as_ref().into();
                }
                ("style", FluentValue::String(n)) => {
                    self.style = n.as_ref().into();
                }
                ("currency", FluentValue::String(n)) => {
                    self.currency = Some(n.to_string());
                }
                ("currencyDisplay", FluentValue::String(n)) => {
                    self.currency_display = n.as_ref().into();
                }
                ("useGrouping", FluentValue::String(n)) => {
                    self.use_grouping = n != "false";
                }
                ("minimumIntegerDigits", FluentValue::Number(n)) => {
                    self.minimum_integer_digits = Some(n.into());
                }
                ("minimumFractionDigits", FluentValue::Number(n)) => {
                    self.minimum_fraction_digits = Some(n.into());
                }
                ("maximumFractionDigits", FluentValue::Number(n)) => {
                    self.maximum_fraction_digits = Some(n.into());
                }
                ("minimumSignificantDigits", FluentValue::Number(n)) => {
                    self.minimum_significant_digits = Some(n.into());
                }
                ("maximumSignificantDigits", FluentValue::Number(n)) => {
                    self.maximum_significant_digits = Some(n.into());
                }
                _ => {}
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FluentNumber {
    pub value: f64,
    pub options: FluentNumberOptions,
}

impl FluentNumber {
    pub const fn new(value: f64, options: FluentNumberOptions) -> Self {
        Self { value, options }
    }

    // Raw stringification has no diagnostic channel. The resolver checks
    // this before calling it so a rejected padding request cannot silently
    // become a successful, unpadded translation.
    pub(crate) fn exceeds_string_output_limit(&self) -> bool {
        let Some(minimum) = self.options.minimum_fraction_digits else {
            return false;
        };
        let raw = self.value.to_string();
        let padding = match raw.split_once('.') {
            Some((_, fraction)) => minimum.saturating_sub(fraction.len()),
            None if minimum != 0 => minimum.saturating_add(1),
            None => 0,
        };
        padding > MAX_FORMATTED_BYTES.saturating_sub(raw.len())
    }

    pub fn as_string(&self) -> Cow<'static, str> {
        let mut val = self.value.to_string();
        if let Some(minfd) = self.options.minimum_fraction_digits {
            if let Some(pos) = val.find('.') {
                let frac_num = val.len() - pos - 1;
                let missing = minfd.saturating_sub(frac_num);
                if missing > MAX_FORMATTED_BYTES.saturating_sub(val.len())
                    || val.try_reserve(missing).is_err()
                {
                    return val.into();
                }
                val.extend(std::iter::repeat_n('0', missing));
            } else if minfd != 0 {
                let padding = minfd.saturating_add(1);
                if padding > MAX_FORMATTED_BYTES.saturating_sub(val.len())
                    || val.try_reserve(padding).is_err()
                {
                    return val.into();
                }
                val.push('.');
                val.extend(std::iter::repeat_n('0', minfd));
            }
        }
        val.into()
    }
}

impl FromStr for FluentNumber {
    type Err = std::num::ParseFloatError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        f64::from_str(input).map(|n| {
            let mfd = input.find('.').map(|pos| input.len() - pos - 1);
            let opts = FluentNumberOptions {
                minimum_fraction_digits: mfd,
                ..Default::default()
            };
            Self::new(n, opts)
        })
    }
}

impl FluentNumber {
    // FTL syntax has already validated the decimal grammar. Check the
    // authored spelling before the raw resolver loses it to binary64.
    pub(crate) fn try_exact_literal(raw: &str) -> Result<Self, &'static str> {
        if raw.len() > 256 {
            return Err("FTL numeric literal is too long");
        }
        let number: Self = raw.parse().map_err(|_| "Invalid FTL numeric literal")?;
        PluralOperands::try_from(&number)?;

        fn decimal_parts(value: &str) -> (bool, &str, &str) {
            let negative = value.starts_with('-');
            let unsigned = value.strip_prefix('-').unwrap_or(value);
            let (integer, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
            (
                negative,
                integer.trim_start_matches('0'),
                fraction.trim_end_matches('0'),
            )
        }

        if decimal_parts(raw) != decimal_parts(&number.value.to_string()) {
            return Err("FTL numeric literal changes during binary64 conversion");
        }
        Ok(number)
    }
}

impl From<FluentNumber> for FluentValue<'_> {
    fn from(input: FluentNumber) -> Self {
        FluentValue::Number(input)
    }
}

macro_rules! from_num {
    ($num:ty) => {
        impl From<$num> for FluentNumber {
            fn from(n: $num) -> Self {
                Self {
                    value: n as f64,
                    options: FluentNumberOptions::default(),
                }
            }
        }
        impl From<&$num> for FluentNumber {
            fn from(n: &$num) -> Self {
                Self {
                    value: *n as f64,
                    options: FluentNumberOptions::default(),
                }
            }
        }
        impl From<FluentNumber> for $num {
            fn from(input: FluentNumber) -> Self {
                input.value as $num
            }
        }
        impl From<&FluentNumber> for $num {
            fn from(input: &FluentNumber) -> Self {
                input.value as $num
            }
        }
        impl From<$num> for FluentValue<'_> {
            fn from(n: $num) -> Self {
                FluentValue::Number(n.into())
            }
        }
        impl From<&$num> for FluentValue<'_> {
            fn from(n: &$num) -> Self {
                FluentValue::Number(n.into())
            }
        }
    };
    ($($num:ty)+) => {
        $(from_num!($num);)+
    };
}

const MAX_PLURAL_FRACTION_DIGITS: usize = 19;
const MAX_PLURAL_INTEGER_VALUE: f64 = (1_u128 << u64::BITS) as f64;

impl TryFrom<&FluentNumber> for PluralOperands {
    type Error = &'static str;

    fn try_from(input: &FluentNumber) -> Result<Self, Self::Error> {
        if !input.value.is_finite() || input.value.abs() >= MAX_PLURAL_INTEGER_VALUE {
            return Err("Fluent number is outside the supported plural operand range");
        }

        // The raw adapter has no rounding engine. rustok-ui-i18n normalizes
        // these options before invoking Fluent; a low-level caller must do
        // the same rather than silently select using an unrounded value.
        if input.options.style != FluentNumberStyle::Decimal
            || input.options.currency.is_some()
            || input.options.maximum_fraction_digits.is_some()
            || input.options.minimum_significant_digits.is_some()
            || input.options.maximum_significant_digits.is_some()
        {
            return Err("Fluent number must be normalized before plural selection");
        }

        let magnitude = input.value.abs();
        let rendered = magnitude.to_string();
        // Above 2^53, the shortest round-trip spelling may denote a
        // different integer than the f64 actually stores. Never construct
        // operands for that different integer.
        if magnitude >= 9_007_199_254_740_992.0 && rendered != format!("{magnitude:.0}") {
            return Err("Fluent number integer operand changes during decimal conversion");
        }
        let (integer, visible_fraction) = rendered.split_once('.').unwrap_or((&rendered, ""));
        if visible_fraction.len() > MAX_PLURAL_FRACTION_DIGITS {
            return Err("Fluent number has too many visible fraction digits");
        }

        let mut fraction = visible_fraction.to_owned();
        if let Some(minimum_fraction_digits) = input.options.minimum_fraction_digits {
            if minimum_fraction_digits > MAX_PLURAL_FRACTION_DIGITS {
                return Err("Fluent number has too many minimum fraction digits");
            }
            if minimum_fraction_digits > fraction.len() {
                let padding = minimum_fraction_digits - fraction.len();
                fraction
                    .try_reserve(padding)
                    .map_err(|_| "Fluent number fraction allocation failed")?;
                fraction.extend(std::iter::repeat_n('0', padding));
            }
        }

        let integer = integer
            .parse::<u64>()
            .map_err(|_| "Fluent number integer operand is out of range")?;
        let trimmed_fraction = fraction.trim_end_matches('0');
        let fraction_operand = if fraction.is_empty() {
            0
        } else {
            fraction
                .parse::<u64>()
                .map_err(|_| "Fluent number fraction operand is out of range")?
        };
        let trimmed_operand = if trimmed_fraction.is_empty() {
            0
        } else {
            trimmed_fraction
                .parse::<u64>()
                .map_err(|_| "Fluent number trimmed fraction operand is out of range")?
        };

        // ICU4X's stable FixedDecimal conversion retains 18 fraction digits.
        // The pinned 2.2.0 raw adapter preserves Fluent's established 19-digit
        // bound without rounding or silently dropping the final digit.
        Ok(PluralOperands::from(RawPluralOperands {
            i: integer,
            v: fraction.len(),
            w: trimmed_fraction.len(),
            f: fraction_operand,
            t: trimmed_operand,
            c: 0,
        }))
    }
}

from_num!(i8 i16 i32 i64 i128 isize);
from_num!(u8 u16 u32 u64 u128 usize);
from_num!(f32 f64);

#[cfg(test)]
mod tests {
    use super::{FluentNumber, FluentNumberOptions, FluentNumberStyle};
    use crate::types::FluentValue;
    use crate::{FluentBundle, FluentResource};
    use icu_plurals::{PluralOperands, RawPluralOperands};

    #[test]
    fn value_from_copy_ref() {
        let x = 1i16;
        let y = &x;
        let z: FluentValue = y.into();
        assert_eq!(z, FluentValue::try_number("1"));
    }

    #[test]
    fn plural_operand_conversion_rejects_invalid_values_and_overflow() {
        for value in [f64::NAN, f64::INFINITY, 1e30, 1e-30] {
            let number = FluentNumber::new(value, FluentNumberOptions::default());
            assert!(PluralOperands::try_from(&number).is_err());
        }

        let unbounded_padding = FluentNumber::new(
            1.0,
            FluentNumberOptions {
                minimum_fraction_digits: Some(usize::MAX),
                ..Default::default()
            },
        );
        assert!(PluralOperands::try_from(&unbounded_padding).is_err());

        let overflowing_padding = FluentNumber::new(
            0.12345678901234567,
            FluentNumberOptions {
                minimum_fraction_digits: Some(21),
                ..Default::default()
            },
        );
        assert!(PluralOperands::try_from(&overflowing_padding).is_err());

        let supported_padding = FluentNumber::new(
            0.12345678901234567,
            FluentNumberOptions {
                minimum_fraction_digits: Some(19),
                ..Default::default()
            },
        );
        let operands =
            RawPluralOperands::from(PluralOperands::try_from(&supported_padding).unwrap());
        assert_eq!(operands.v, 19);

        let nineteenth_fraction_digit = FluentNumber::new(1e-19, FluentNumberOptions::default());
        let operands =
            RawPluralOperands::from(PluralOperands::try_from(&nineteenth_fraction_digit).unwrap());
        assert_eq!(operands.v, 19);
        assert_eq!(operands.f, 1);
        assert_eq!(operands.t, 1);
    }

    #[test]
    fn plural_operands_reject_unnormalized_options_and_lossy_integer_spelling() {
        for options in [
            FluentNumberOptions {
                maximum_fraction_digits: Some(0),
                ..Default::default()
            },
            FluentNumberOptions {
                minimum_significant_digits: Some(2),
                ..Default::default()
            },
            FluentNumberOptions {
                maximum_significant_digits: Some(2),
                ..Default::default()
            },
            FluentNumberOptions {
                style: FluentNumberStyle::Percent,
                ..Default::default()
            },
        ] {
            let number = FluentNumber::new(1.4, options);
            assert!(PluralOperands::try_from(&number).is_err());
        }

        let lossy = FluentNumber::new(1_000_000_000_000_000_128.0, Default::default());
        assert!(PluralOperands::try_from(&lossy).is_err());
        let exact = FluentNumber::new(9_007_199_254_740_992.0, Default::default());
        let operands = RawPluralOperands::from(PluralOperands::try_from(&exact).unwrap());
        assert_eq!(operands.i, 9_007_199_254_740_992);

        let scaled = FluentNumber::new(
            -1.2,
            FluentNumberOptions {
                minimum_fraction_digits: Some(3),
                ..Default::default()
            },
        );
        let operands = RawPluralOperands::from(PluralOperands::try_from(&scaled).unwrap());
        assert_eq!(operands.i, 1);
        assert_eq!(operands.v, 3);
        assert_eq!(operands.w, 1);
        assert_eq!(operands.f, 200);
        assert_eq!(operands.t, 2);
        assert_eq!(operands.c, 0);
    }

    #[test]
    fn plural_matching_rejects_invalid_numbers_without_panicking() {
        let bundle: FluentBundle<FluentResource> = FluentBundle::new(vec!["en".parse().unwrap()]);
        let scope = crate::resolver::Scope::new(&bundle, None, None);
        let one: FluentValue<'_> = "one".into();

        for number in [
            FluentNumber::new(1e-30, FluentNumberOptions::default()),
            FluentNumber::new(
                1.0,
                FluentNumberOptions {
                    minimum_fraction_digits: Some(usize::MAX),
                    ..Default::default()
                },
            ),
        ] {
            let value = FluentValue::Number(number);
            assert!(!one.matches(&value, &scope));
        }
    }

    #[test]
    fn number_string_padding_is_bounded_and_zero_precision_is_a_noop() {
        let zero_precision = FluentNumber::new(
            1.0,
            FluentNumberOptions {
                minimum_fraction_digits: Some(0),
                ..Default::default()
            },
        );
        assert_eq!(zero_precision.as_string(), "1");

        let excessive_precision = FluentNumber::new(
            1.5,
            FluentNumberOptions {
                minimum_fraction_digits: Some(usize::MAX),
                ..Default::default()
            },
        );
        assert_eq!(excessive_precision.as_string(), "1.5");
    }
}

#[cfg(test)]
mod exact_match_admission_tests {
    use super::{FluentNumber, FluentNumberOptions};
    use crate::{FluentBundle, FluentResource, FluentValue, resolver::Scope};

    #[test]
    fn public_matches_rejects_invalid_numeric_operands_in_both_positions() {
        let bundle: FluentBundle<FluentResource> = FluentBundle::new(vec!["en".parse().unwrap()]);
        let scope = Scope::new(&bundle, None, None);
        let one = FluentValue::from(1);
        for number in [
            FluentNumber::new(f64::INFINITY, Default::default()),
            FluentNumber::new(1e-30, Default::default()),
            FluentNumber::new(1.0, FluentNumberOptions {
                maximum_fraction_digits: Some(0),
                ..Default::default()
            }),
            FluentNumber::new(1.0, FluentNumberOptions {
                minimum_fraction_digits: Some(20),
                ..Default::default()
            }),
        ] {
            let invalid = FluentValue::Number(number);
            assert!(!invalid.matches(&invalid, &scope));
            assert!(!one.matches(&invalid, &scope));
            assert!(!invalid.matches(&one, &scope));
        }
        let scaled = FluentValue::try_number("1.00");
        assert!(one.matches(&scaled, &scope));
        assert!(scaled.matches(&one, &scope));
        assert!(FluentValue::from(0).matches(&FluentValue::from(-0.0), &scope));
    }
}
