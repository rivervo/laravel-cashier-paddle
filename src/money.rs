//! The built-in money formatter.
//!
//! Cashier Paddle formats money with PHP's `intl` extension, which uses ICU and the Unicode CLDR.
//! This formatter uses ICU4X with the same CLDR data: the locale's currency symbol and its
//! position, the locale's separators, and as many decimals as CLDR gives the currency, such as
//! `$1,234.56` for `en`, `1.234,56 €` for `de`, or `1 234,56 ₽` for `ru`.

use fixed_decimal::Decimal;
use icu_decimal::DecimalFormatter;
use icu_experimental::dimension::currency::CurrencyType;
use icu_experimental::dimension::currency::formatter::CurrencyFormatter;
use icu_locale_core::Locale;

/// Options for formatting a money value: the `$options` of Cashier Paddle's `formatAmount`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FormatOptions {
    /// The fewest decimals to show, as `NumberFormatter::MIN_FRACTION_DIGITS`. Trailing zeros
    /// beyond it are dropped, so `Some(0)` formats `1200` cents as `$12`.
    pub min_fraction_digits: Option<u32>,
}

impl FormatOptions {
    /// Formats with at least `digits` decimals.
    pub fn min_fraction_digits(digits: u32) -> Self {
        Self {
            min_fraction_digits: Some(digits),
        }
    }
}

/// Returns how many decimals the ISO 4217 currency `code` has: the subunit that converts an
/// amount in the smallest unit into the currency's main unit, as `Money\Currencies\ISOCurrencies`
/// does.
pub fn minor_units(code: &str) -> u32 {
    match code {
        "BIF" | "CLP" | "DJF" | "GNF" | "ISK" | "JPY" | "KMF" | "KRW" | "PYG" | "RWF" | "UGX" | "UYI" | "VND"
        | "VUV" | "XAF" | "XOF" | "XPF" => 0,
        "BHD" | "IQD" | "JOD" | "KWD" | "LYD" | "OMR" | "TND" => 3,
        "CLF" | "UYW" => 4,
        _ => 2,
    }
}

/// Parses a PHP locale, such as `en`, `de_DE`, or `az-Latn-AZ`, falling back to the root locale
/// as ICU does for a locale it doesn't know.
fn locale(locale: &str) -> Locale {
    locale.replace('_', "-").parse().unwrap_or(Locale::UNKNOWN)
}

/// Formats `amount`, in the smallest unit of `currency`, for `locale`.
pub(crate) fn format(amount: i64, currency: &str, locale_name: &str, options: &FormatOptions) -> String {
    let locale = locale(locale_name);
    let value = decimal(amount, minor_units(currency));

    let Ok(code) = currency.parse::<CurrencyType>() else {
        return format!("{currency}\u{a0}{value}");
    };

    let Ok(formatter) = CurrencyFormatter::try_new_symbol((&locale).into(), code, Default::default()) else {
        return format!("{currency}\u{a0}{value}");
    };

    let formatted = formatter.format_fixed_decimal(&value).to_string();

    match options.min_fraction_digits {
        Some(min) => trim_fraction(&formatted, &locale, min),
        None => formatted,
    }
}

/// Returns `amount` in the smallest unit as a decimal of the main unit.
fn decimal(amount: i64, digits: u32) -> Decimal {
    let mut value = Decimal::from(amount);
    value.multiply_pow10(-(digits as i16));
    value
}

/// Drops the trailing zeros of the fraction in `formatted`, keeping at least `min` decimals.
fn trim_fraction(formatted: &str, locale: &Locale, min: u32) -> String {
    let Ok(formatter) = DecimalFormatter::try_new(locale.into(), Default::default()) else {
        return formatted.to_owned();
    };

    // Learn the locale's digits and decimal separator from samples...
    let half: Decimal = "0.5".parse().expect("the sample is a decimal");
    let half: Vec<char> = formatter.format(&half).to_string().chars().collect();
    let [zero, .., _] = half[..] else {
        return formatted.to_owned();
    };
    let separator: String = half[1..half.len() - 1].iter().collect();
    let sample: Decimal = "0.123456789".parse().expect("the sample is a decimal");
    let digits: Vec<char> = formatter
        .format(&sample)
        .to_string()
        .chars()
        .filter(|character| !separator.contains(*character))
        .collect();

    if separator.is_empty() {
        return formatted.to_owned();
    }

    let Some(start) = formatted.rfind(&separator) else {
        return formatted.to_owned();
    };

    let fraction_start = start + separator.len();
    let fraction: String = formatted[fraction_start..]
        .chars()
        .take_while(|character| digits.contains(character) || character.is_ascii_digit())
        .collect();

    let mut kept: Vec<char> = fraction.chars().collect();
    while kept.len() > min as usize && kept.last() == Some(&zero) {
        kept.pop();
    }

    let mut trimmed = formatted[..start].to_owned();
    if !kept.is_empty() {
        trimmed.push_str(&separator);
        trimmed.extend(kept);
    }
    trimmed.push_str(&formatted[fraction_start + fraction.len()..]);

    trimmed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(amount: i64, currency: &str, locale: &str) -> String {
        format(amount, currency, locale, &FormatOptions::default())
    }

    #[test]
    fn it_formats_with_the_locales_cldr_data() {
        assert_eq!(plain(1299, "USD", "en"), "$12.99");
        assert_eq!(plain(123_456_789, "EUR", "en"), "€1,234,567.89");
        assert_eq!(plain(-500, "GBP", "en"), "-£5.00");
        assert_eq!(plain(1500, "JPY", "en"), "¥1,500");
        assert_eq!(plain(1500, "CHF", "en"), "CHF\u{a0}15.00");
        assert_eq!(plain(0, "USD", "en"), "$0.00");
        assert_eq!(plain(123_456, "AZN", "az"), "1.234,56\u{a0}₼");
        assert_eq!(plain(123_456, "EUR", "de"), "1.234,56\u{a0}€");
        assert_eq!(plain(123_456, "EUR", "de_DE"), "1.234,56\u{a0}€");
        assert_eq!(plain(123_456, "RUB", "ru"), "1\u{a0}234,56\u{a0}₽");
        assert_eq!(plain(123_456, "EUR", "fr"), "1\u{202f}234,56\u{a0}€");
        assert_eq!(plain(123_456, "USD", "az"), "1.234,56\u{a0}US$");
    }

    #[test]
    fn it_drops_trailing_zeros_down_to_the_minimum_fraction_digits() {
        let none = FormatOptions::min_fraction_digits(0);
        let two = FormatOptions::min_fraction_digits(2);

        assert_eq!(format(1200, "USD", "en", &none), "$12");
        assert_eq!(format(1250, "USD", "en", &none), "$12.5");
        assert_eq!(format(1250, "USD", "en", &two), "$12.50");
        assert_eq!(format(120_000, "EUR", "de", &none), "1.200\u{a0}€");
        assert_eq!(format(123_450, "RUB", "ru", &none), "1\u{a0}234,5\u{a0}₽");
        assert_eq!(format(1500, "JPY", "en", &none), "¥1,500");
    }
}
