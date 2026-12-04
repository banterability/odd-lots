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

    /// Half a cent rounds away from zero. Every amount in the app is rounded
    /// here and nowhere else, so they all follow the same rule.
    pub fn from_dollars(dollars: Decimal) -> Self {
        let cents = (dollars * Decimal::ONE_HUNDRED)
            .round_dp_with_strategy(0, RoundingStrategy::MidpointAwayFromZero);
        Self(i64::try_from(cents).expect("an amount in cents fits in an i64"))
    }

    pub fn for_shares(shares: u32, price: Decimal) -> Self {
        Self::from_dollars(price * Decimal::from(shares))
    }

    pub fn signed(self) -> String {
        if self.0 < 0 {
            format!("▼ {self}")
        } else {
            format!("▲ +{self}")
        }
    }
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
        write!(f, "{sign}${}.{:02}", grouped(cents / 100), cents % 100)
    }
}

fn grouped(n: u64) -> String {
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

    fn dec(s: &str) -> Decimal {
        s.parse().unwrap()
    }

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
        assert_eq!(Cents::new(0).signed(), "▲ +$0.00");
    }
}
