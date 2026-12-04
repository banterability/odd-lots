use std::collections::HashMap;

use rust_decimal::Decimal;

use crate::finnhub::Quote;
use crate::lots::{Lot, Security};
use crate::money::Cents;

pub fn dec(s: &str) -> Decimal {
    s.parse().unwrap()
}

pub fn usd(s: &str) -> Cents {
    Cents::from_dollars(dec(s))
}

/// Lots are `(date, price, shares)`.
pub fn security(symbol: &str, lots: &[(&str, &str, u32)]) -> Security {
    Security {
        symbol: symbol.to_string(),
        transactions: lots
            .iter()
            .map(|&(date, price, shares)| Lot {
                date: date.parse().unwrap(),
                price: dec(price),
                shares,
            })
            .collect(),
    }
}

pub fn asts() -> Security {
    security(
        "ASTS",
        &[("2026-07-01", "86.2", 10), ("2026-11-05", "30.49", 25)],
    )
}

pub fn bksy() -> Security {
    security("BKSY", &[("2026-08-20", "26.8", 10)])
}

/// A quote whose range for the day is just its price.
pub fn quote(price: &str) -> Quote {
    Quote {
        price: dec(price),
        day_high: dec(price),
        day_low: dec(price),
    }
}

pub fn quotes(by_symbol: &[(&str, &str)]) -> HashMap<String, Quote> {
    by_symbol
        .iter()
        .map(|&(symbol, price)| (symbol.to_string(), quote(price)))
        .collect()
}
