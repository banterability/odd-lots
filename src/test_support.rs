use std::collections::HashMap;
use std::path::PathBuf;
use std::{env, fs, process};

use rust_decimal::Decimal;

use crate::finnhub::Quote;
use crate::lots::{Lot, Security};
use crate::money::Cents;

/// A directory of its own for one test, removed when the test ends.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new(test: &str) -> Self {
        let directory = env::temp_dir().join(format!("oddlots-{}-{test}", process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        Self(directory)
    }

    pub fn with_lots(test: &str, json: &str) -> Self {
        let scratch = Self::new(test);
        fs::create_dir_all(scratch.lots_path().parent().unwrap()).unwrap();
        fs::write(scratch.lots_path(), json).unwrap();
        scratch
    }

    pub fn lots_path(&self) -> PathBuf {
        self.0.join("data/lots.json")
    }

    pub fn lots_file(&self) -> String {
        fs::read_to_string(self.lots_path()).unwrap()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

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
