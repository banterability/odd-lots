use std::cmp::Ordering;
use std::fmt;
use std::iter::Sum;
use std::ops::{Add, Sub};

use rust_decimal::{Decimal, RoundingStrategy};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Cents(i64);

impl Cents {
    pub const fn new(cents: i64) -> Self {
        Self(cents)
    }

    /// This *should be* the only place amounts are rounded 🤞
    pub fn from_dollars(dollars: Decimal) -> Self {
        let cents = (dollars * Decimal::ONE_HUNDRED)
            .round_dp_with_strategy(0, RoundingStrategy::MidpointAwayFromZero);
        Self(i64::try_from(cents).expect("an amount in cents fits in an i64"))
    }

    pub fn for_shares(shares: u32, price: Decimal) -> Self {
        Self::from_dollars(price * Decimal::from(shares))
    }

    /// The lowest whole-cent price at which `shares` are worth at least this
    /// amount.
    pub fn break_even(self, shares: u32) -> Decimal {
        let shares = i64::from(shares);
        let rounded_up = self.0.div_euclid(shares) + i64::from(self.0.rem_euclid(shares) != 0);
        Decimal::new(rounded_up, 2)
    }

    pub fn signed(self) -> String {
        match self.0.cmp(&0) {
            Ordering::Less => format!("▼ {self}"),
            Ordering::Equal => format!("= {self}"),
            Ordering::Greater => format!("▲ +{self}"),
        }
    }
}

/// At or below this, any number of shares is worth an amount `Cents` can hold.
const MAX_PRICE: Decimal = Decimal::from_parts(10_000_000, 0, 0, false, 0);

/// A price to as many decimal places as it was given, and at least two. An
/// amount of `Cents` would round away the fraction of a cent.
pub fn full_price(mut price: Decimal) -> String {
    if price.scale() < 2 {
        price.rescale(2);
    }
    let digits = price.to_string();
    match digits.split_once('.') {
        Some((dollars, fraction)) if !dollars.starts_with('-') => {
            let dollars = dollars.parse().map(with_commas).unwrap_or_default();
            format!("${dollars}.{fraction}")
        }
        _ => format!("${digits}"),
    }
}

pub fn parse_price(text: &str) -> Option<Decimal> {
    let text = text.trim();
    let price: Decimal = text.strip_prefix('$').unwrap_or(text).parse().ok()?;
    (Decimal::ZERO..=MAX_PRICE)
        .contains(&price)
        .then_some(price)
}

impl Add for Cents {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self(self.0 + other.0)
    }
}

impl Sub for Cents {
    type Output = Self;

    fn sub(self, other: Self) -> Self {
        Self(self.0 - other.0)
    }
}

impl Sum for Cents {
    fn sum<I: Iterator<Item = Self>>(amounts: I) -> Self {
        amounts.fold(Self::default(), Add::add)
    }
}

impl fmt::Display for Cents {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sign = if self.0 < 0 { "-" } else { "" };
        let cents = self.0.unsigned_abs();
        write!(f, "{sign}${}.{:02}", with_commas(cents / 100), cents % 100)
    }
}

pub fn with_commas(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::dec;

    #[test]
    fn shares_at_a_price_are_worth_whole_cents() {
        assert_eq!(Cents::for_shares(10, dec("86.2")), Cents::new(86_200));
        assert_eq!(Cents::for_shares(25, dec("30.49")), Cents::new(76_225));
    }

    #[test]
    fn half_a_cent_rounds_away_from_zero() {
        assert_eq!(Cents::for_shares(3, dec("10.835")), Cents::new(3_251));
        assert_eq!(Cents::from_dollars(dec("2.675")), Cents::new(268));
        assert_eq!(Cents::from_dollars(dec("-2.675")), Cents::new(-268));
        assert_eq!(Cents::from_dollars(dec("0.005")), Cents::new(1));
        assert_eq!(Cents::from_dollars(dec("-0.005")), Cents::new(-1));
    }

    #[test]
    fn less_than_half_a_cent_rounds_toward_zero() {
        assert_eq!(Cents::from_dollars(dec("32.5049")), Cents::new(3_250));
        assert_eq!(Cents::from_dollars(dec("-32.5049")), Cents::new(-3_250));
    }

    #[test]
    fn amounts_add_subtract_and_sum() {
        let cost = Cents::new(86_200);
        let value = Cents::new(35_980);
        assert_eq!(value - cost, Cents::new(-50_220));
        assert_eq!(cost + Cents::new(76_225), Cents::new(162_425));
        assert_eq!(
            [cost, Cents::new(76_225)].into_iter().sum::<Cents>(),
            Cents::new(162_425)
        );
    }

    #[test]
    fn a_price_in_full_keeps_its_decimals_and_has_at_least_two() {
        assert_eq!(full_price(dec("10.835")), "$10.835");
        assert_eq!(full_price(dec("86.2")), "$86.20");
        assert_eq!(full_price(dec("22")), "$22.00");
        assert_eq!(full_price(dec("0.0725")), "$0.0725");
        assert_eq!(full_price(dec("704250.5")), "$704,250.50");
    }

    #[test]
    fn a_price_can_be_typed_with_or_without_a_dollar_sign() {
        assert_eq!(parse_price("22"), Some(dec("22")));
        assert_eq!(parse_price("$22.50"), Some(dec("22.5")));
        assert_eq!(parse_price(" 10.835 "), Some(dec("10.835")));
        assert_eq!(parse_price("0"), Some(dec("0")));
    }

    #[test]
    fn a_price_that_is_not_a_number_is_refused() {
        assert_eq!(parse_price(""), None);
        assert_eq!(parse_price("abc"), None);
        assert_eq!(parse_price("nan"), None);
        assert_eq!(parse_price("inf"), None);
    }

    #[test]
    fn a_price_below_zero_or_beyond_the_limit_is_refused() {
        assert_eq!(parse_price("-5"), None);
        assert_eq!(parse_price("10000000"), Some(dec("10000000")));
        assert_eq!(parse_price("10000000.01"), None);
        assert_eq!(parse_price("99999999999999999999"), None);
    }

    #[test]
    fn break_even_rounds_up_to_the_cent() {
        assert_eq!(Cents::new(1_000).break_even(3), dec("3.34"));
        assert_eq!(Cents::new(162_425).break_even(35), dec("46.41"));
    }

    #[test]
    fn break_even_does_not_round_up_an_exact_cent() {
        assert_eq!(Cents::new(7).break_even(1), dec("0.07"));
        assert_eq!(Cents::new(1_000).break_even(4), dec("2.5"));
    }

    #[test]
    fn whole_numbers_get_a_comma_every_three_digits() {
        assert_eq!(with_commas(35), "35");
        assert_eq!(with_commas(1_234), "1,234");
        assert_eq!(with_commas(1_234_567), "1,234,567");
    }

    #[test]
    fn displays_as_dollars_with_thousands_grouped() {
        assert_eq!(Cents::new(0).to_string(), "$0.00");
        assert_eq!(Cents::new(7).to_string(), "$0.07");
        assert_eq!(Cents::new(3_598).to_string(), "$35.98");
        assert_eq!(Cents::new(125_930).to_string(), "$1,259.30");
        assert_eq!(Cents::new(99_999_999).to_string(), "$999,999.99");
        assert_eq!(Cents::new(123_456_789).to_string(), "$1,234,567.89");
    }

    #[test]
    fn displays_a_negative_amount_with_the_sign_first() {
        assert_eq!(Cents::new(-500).to_string(), "-$5.00");
    }

    #[test]
    fn signed_marks_a_gain_or_a_loss() {
        assert_eq!(Cents::new(13_725).signed(), "▲ +$137.25");
        assert_eq!(Cents::new(-36_495).signed(), "▼ -$364.95");
    }

    #[test]
    fn signed_marks_zero_as_neither() {
        assert_eq!(Cents::new(0).signed(), "= $0.00");
    }
}
