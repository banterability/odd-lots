use rust_decimal::Decimal;

use crate::money::Cents;

pub fn dec(s: &str) -> Decimal {
    s.parse().unwrap()
}

pub fn usd(s: &str) -> Cents {
    Cents::from_dollars(dec(s))
}
