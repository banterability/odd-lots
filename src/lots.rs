use std::path::Path;
use std::{fs, io};

use jiff::civil::Date;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Security {
    pub symbol: String,
    pub transactions: Vec<Lot>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lot {
    pub date: Date,
    #[serde(with = "rust_decimal::serde::float")]
    pub price: Decimal,
    pub shares: u32,
}

pub fn read(path: &Path) -> Result<Vec<Security>, String> {
    let unreadable = |reason: String| format!("couldn't read {}: {reason}", path.display());
    let json = fs::read_to_string(path).map_err(|error| unreadable(error.to_string()))?;
    from_json(&json).map_err(|error| unreadable(error.to_string()))
}

/// Adds a lot to the file at `path`, creating the file if it isn't there. The
/// file is read afresh each time, so a change made to it since it was last
/// read is kept.
pub fn add(path: &Path, symbol: &str, lot: Lot) -> Result<(), String> {
    let mut lots = if path.exists() {
        read(path)?
    } else {
        Vec::new()
    };
    insert(&mut lots, symbol, lot);

    let unwritable = |error: io::Error| format!("couldn't write {}: {error}", path.display());
    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory).map_err(unwritable)?;
    }
    fs::write(path, to_json(&lots)).map_err(unwritable)
}

pub fn from_json(json: &str) -> serde_json::Result<Vec<Security>> {
    serde_json::from_str(json)
}

pub fn to_json(lots: &[Security]) -> String {
    let mut json = serde_json::to_string_pretty(lots).expect("lots serialise to JSON");
    json.push('\n');
    json
}

/// A lot goes after the last one dated on or before it, so lots stay in date
/// order and those bought on the same day stay in the order they were added.
pub fn insert(lots: &mut Vec<Security>, symbol: &str, lot: Lot) {
    let index = match lots.iter().position(|s| s.symbol == symbol) {
        Some(index) => index,
        None => {
            lots.push(Security {
                symbol: symbol.to_string(),
                transactions: Vec::new(),
            });
            lots.len() - 1
        }
    };
    let transactions = &mut lots[index].transactions;
    let after = transactions
        .iter()
        .rposition(|t| t.date <= lot.date)
        .map_or(0, |last| last + 1);
    transactions.insert(after, lot);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{Scratch, dec};

    const WRITTEN_BY_RUBY: &str = r#"[
  {
    "symbol": "ASTS",
    "transactions": [
      {
        "date": "2026-07-01",
        "price": 86.2,
        "shares": 10
      },
      {
        "date": "2026-11-05",
        "price": 10.835,
        "shares": 25
      }
    ]
  },
  {
    "symbol": "BKSY",
    "transactions": [
      {
        "date": "2026-08-20",
        "price": 22.0,
        "shares": 10
      }
    ]
  }
]
"#;

    fn lot(date: &str, price: &str) -> Lot {
        Lot {
            date: date.parse().unwrap(),
            price: dec(price),
            shares: 10,
        }
    }

    fn asts(transactions: Vec<Lot>) -> Vec<Security> {
        vec![Security {
            symbol: "ASTS".to_string(),
            transactions,
        }]
    }

    fn prices(lots: &[Security], symbol: &str) -> Vec<String> {
        let security = lots.iter().find(|s| s.symbol == symbol).unwrap();
        security
            .transactions
            .iter()
            .map(|t| t.price.to_string())
            .collect()
    }

    const ONE_LOT: &str = r#"[
  {
    "symbol": "ASTS",
    "transactions": [
      {
        "date": "2026-07-01",
        "price": 86.2,
        "shares": 10
      }
    ]
  }
]
"#;

    #[test]
    fn add_creates_the_file_and_the_directory_it_lives_in() {
        let scratch = Scratch::new("add-creates");
        let added = add(&scratch.lots_path(), "ASTS", lot("2026-07-01", "86.2"));
        assert_eq!(added, Ok(()));
        assert_eq!(scratch.lots_file(), ONE_LOT);
    }

    #[test]
    fn add_puts_the_lot_into_the_file_as_it_stands() {
        let scratch = Scratch::with_lots("add-inserts", ONE_LOT);
        let added = add(&scratch.lots_path(), "ASTS", lot("2026-06-15", "90"));
        assert_eq!(added, Ok(()));
        let file = from_json(&scratch.lots_file()).unwrap();
        assert_eq!(prices(&file, "ASTS"), ["90", "86.2"]);
    }

    #[test]
    fn add_leaves_a_file_it_cannot_read_as_it_was() {
        let scratch = Scratch::with_lots("add-unreadable", "not json");
        let added = add(&scratch.lots_path(), "ASTS", lot("2026-07-01", "86.2"));
        let expected = format!("couldn't read {}: ", scratch.lots_path().display());
        assert!(
            added.clone().unwrap_err().starts_with(&expected),
            "{added:?}"
        );
        assert_eq!(scratch.lots_file(), "not json");
    }

    #[test]
    fn add_says_which_file_it_could_not_write() {
        let scratch = Scratch::new("add-unwritable");
        let in_the_way = scratch.lots_path().parent().unwrap().to_path_buf();
        fs::write(in_the_way, "a file where the directory should be").unwrap();
        let added = add(&scratch.lots_path(), "ASTS", lot("2026-07-01", "86.2"));
        let expected = format!("couldn't write {}: ", scratch.lots_path().display());
        assert!(
            added.clone().unwrap_err().starts_with(&expected),
            "{added:?}"
        );
    }

    #[test]
    fn reads_each_security_and_its_lots() {
        let lots = from_json(WRITTEN_BY_RUBY).unwrap();
        let symbols: Vec<&str> = lots.iter().map(|s| s.symbol.as_str()).collect();
        assert_eq!(symbols, ["ASTS", "BKSY"]);
        assert_eq!(
            lots[0].transactions[1],
            Lot {
                date: "2026-11-05".parse().unwrap(),
                price: dec("10.835"),
                shares: 25,
            }
        );
    }

    #[test]
    fn writes_what_it_read_byte_for_byte() {
        let lots = from_json(WRITTEN_BY_RUBY).unwrap();
        assert_eq!(to_json(&lots), WRITTEN_BY_RUBY);
    }

    #[test]
    fn writes_a_whole_dollar_price_with_a_decimal_point() {
        let lots = from_json(&WRITTEN_BY_RUBY.replace("22.0", "22")).unwrap();
        assert_eq!(to_json(&lots), WRITTEN_BY_RUBY);
    }

    #[test]
    fn writes_a_security_with_no_lots() {
        assert_eq!(
            to_json(&asts(vec![])),
            "[\n  {\n    \"symbol\": \"ASTS\",\n    \"transactions\": []\n  }\n]\n"
        );
    }

    #[test]
    fn a_date_that_is_not_on_the_calendar_is_an_error() {
        assert!(from_json(&WRITTEN_BY_RUBY.replace("2026-07-01", "2026-02-30")).is_err());
    }

    #[test]
    fn insert_appends_a_lot_on_a_new_latest_date() {
        let mut lots = asts(vec![lot("2026-07-01", "86.2"), lot("2026-11-05", "30.49")]);
        insert(&mut lots, "ASTS", lot("2026-11-18", "25.75"));
        assert_eq!(prices(&lots, "ASTS"), ["86.2", "30.49", "25.75"]);
    }

    #[test]
    fn insert_puts_a_back_dated_lot_after_those_dated_on_or_before_it() {
        let mut lots = asts(vec![
            lot("2026-07-01", "86.2"),
            lot("2026-08-20", "26.8"),
            lot("2026-11-05", "30.49"),
        ]);
        insert(&mut lots, "ASTS", lot("2026-08-20", "25"));
        assert_eq!(prices(&lots, "ASTS"), ["86.2", "26.8", "25", "30.49"]);
    }

    #[test]
    fn insert_puts_the_earliest_lot_first() {
        let mut lots = asts(vec![lot("2026-07-01", "86.2"), lot("2026-11-05", "30.49")]);
        insert(&mut lots, "ASTS", lot("2026-06-15", "90"));
        assert_eq!(prices(&lots, "ASTS"), ["90", "86.2", "30.49"]);
    }

    #[test]
    fn insert_leaves_lots_on_the_same_day_in_order() {
        let same_day = ["71", "72", "73", "74", "75", "76", "77"];
        let mut lots = asts(same_day.iter().map(|p| lot("2026-07-08", p)).collect());
        insert(&mut lots, "ASTS", lot("2026-07-08", "78"));
        assert_eq!(
            prices(&lots, "ASTS"),
            ["71", "72", "73", "74", "75", "76", "77", "78"]
        );
    }

    #[test]
    fn insert_adds_a_security_for_a_new_symbol() {
        let mut lots = asts(vec![lot("2026-07-01", "86.2")]);
        insert(&mut lots, "BKSY", lot("2026-08-20", "26.8"));
        let symbols: Vec<&str> = lots.iter().map(|s| s.symbol.as_str()).collect();
        assert_eq!(symbols, ["ASTS", "BKSY"]);
        assert_eq!(prices(&lots, "BKSY"), ["26.8"]);
    }
}
