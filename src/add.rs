use std::error::Error;
use std::fs;
use std::io::{BufRead, Write};
use std::path::Path;

use jiff::civil::Date;

use crate::lots::{self, Lot};
use crate::money::{self, Cents};

const HEADING: &str = "\x1b[36;1m";
const DIM: &str = "\x1b[2m";
const RESET: &str = "\x1b[0m";

pub fn run(
    path: &Path,
    today: Date,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> Result<(), Box<dyn Error>> {
    let mut lots = if path.exists() {
        let unreadable = |reason: String| format!("couldn't read {}: {reason}", path.display());
        let json = fs::read_to_string(path).map_err(|error| unreadable(error.to_string()))?;
        lots::from_json(&json).map_err(|error| unreadable(error.to_string()))?
    } else {
        let question = format!("No {} found. Create one", path.display());
        let answer = prompt(input, output, &question, Some("n"))?;
        if !matches!(answer.to_lowercase().as_str(), "y" | "yes") {
            return Err("aborted".into());
        }
        Vec::new()
    };

    let answer = prompt(input, output, "Date", Some(&today.to_string()))?;
    let date: Date = answer
        .parse()
        .map_err(|_| format!("not a date: {answer}"))?;
    let symbol = prompt(input, output, "Symbol", None)?.to_uppercase();
    let answer = prompt(input, output, "Price", None)?;
    let price = money::parse_price(&answer).ok_or_else(|| format!("not a price: {answer}"))?;
    let answer = prompt(input, output, "Shares", None)?;
    let shares = answer
        .parse()
        .ok()
        .filter(|&shares: &u32| shares > 0)
        .ok_or_else(|| format!("not a number of shares: {answer}"))?;

    lots::insert(
        &mut lots,
        &symbol,
        Lot {
            date,
            price,
            shares,
        },
    );
    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory)?;
    }
    fs::write(path, lots::to_json(&lots))?;

    let price = Cents::from_dollars(price);
    writeln!(output, "added {shares} {symbol} @ {price} on {date}")?;
    Ok(())
}

/// Asks until there's an answer, taking an empty line as `default` when there
/// is one.
fn prompt(
    input: &mut impl BufRead,
    output: &mut impl Write,
    label: &str,
    default: Option<&str>,
) -> Result<String, Box<dyn Error>> {
    let suffix = default
        .map(|default| format!(" {DIM}({default}){RESET}"))
        .unwrap_or_default();
    loop {
        write!(output, "  {HEADING}{label}?{RESET}{suffix} ")?;
        output.flush()?;

        let mut line = String::new();
        if input.read_line(&mut line)? == 0 {
            return Err("aborted".into());
        }
        match (line.trim(), default) {
            ("", None) => continue,
            ("", Some(default)) => return Ok(default.to_string()),
            (answer, _) => return Ok(answer.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::{env, fs, process};

    use jiff::civil::date;

    use super::*;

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

    const TWO_SYMBOLS: &str = r#"[
  {
    "symbol": "ASTS",
    "transactions": [
      {
        "date": "2026-07-01",
        "price": 86.2,
        "shares": 10
      }
    ]
  },
  {
    "symbol": "BKSY",
    "transactions": [
      {
        "date": "2026-11-12",
        "price": 22.0,
        "shares": 5
      }
    ]
  }
]
"#;

    /// A directory of its own for one test, removed when the test ends.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(test: &str) -> Self {
            let dir = env::temp_dir().join(format!("oddlots-{}-{test}", process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn with_lots(test: &str, json: &str) -> Self {
            let scratch = Self::new(test);
            fs::create_dir_all(scratch.lots_path().parent().unwrap()).unwrap();
            fs::write(scratch.lots_path(), json).unwrap();
            scratch
        }

        fn lots_path(&self) -> PathBuf {
            self.0.join("data/lots.json")
        }

        fn add(&self, typed: &str) -> (Result<(), String>, String) {
            let mut output = Vec::new();
            let result = run(
                &self.lots_path(),
                date(2026, 11, 12),
                &mut typed.as_bytes(),
                &mut output,
            );
            (
                result.map_err(|error| error.to_string()),
                String::from_utf8(output).unwrap(),
            )
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn adds_a_lot_dated_today_by_default() {
        let scratch = Scratch::with_lots("adds", ONE_LOT);
        let (result, output) = scratch.add("\nbksy\n$22\n5\n");
        assert_eq!(result, Ok(()));
        assert_eq!(
            fs::read_to_string(scratch.lots_path()).unwrap(),
            TWO_SYMBOLS
        );
        assert!(output.contains("(2026-11-12)"), "{output}");
        assert!(
            output.ends_with("added 5 BKSY @ $22.00 on 2026-11-12\n"),
            "{output}"
        );
    }

    #[test]
    fn asks_again_until_there_is_an_answer() {
        let scratch = Scratch::with_lots("asks-again", ONE_LOT);
        let (result, output) = scratch.add("\n\n\nBKSY\n22\n5\n");
        assert_eq!(result, Ok(()));
        assert_eq!(output.matches("Symbol?").count(), 3);
    }

    #[test]
    fn offers_to_create_a_missing_file() {
        let scratch = Scratch::new("creates");
        let (result, output) = scratch.add("y\n2026-07-01\nASTS\n86.2\n10\n");
        assert_eq!(result, Ok(()));
        assert!(output.contains("Create one?"), "{output}");
        assert_eq!(fs::read_to_string(scratch.lots_path()).unwrap(), ONE_LOT);
    }

    #[test]
    fn leaves_a_missing_file_missing_unless_told_to_create_it() {
        let scratch = Scratch::new("declines");
        let (result, _) = scratch.add("\n");
        assert_eq!(result, Err("aborted".to_string()));
        assert!(!scratch.lots_path().exists());
    }

    #[test]
    fn a_bad_answer_is_an_error_and_nothing_is_written() {
        let bad_answers = [
            ("tomorrow\n", "not a date: tomorrow"),
            ("\nBKSY\nabc\n", "not a price: abc"),
            ("\nBKSY\n-22\n", "not a price: -22"),
            ("\nBKSY\n22\nfive\n", "not a number of shares: five"),
            ("\nBKSY\n22\n0\n", "not a number of shares: 0"),
        ];
        for (i, (typed, message)) in bad_answers.into_iter().enumerate() {
            let scratch = Scratch::with_lots(&format!("bad-answer-{i}"), ONE_LOT);
            let (result, _) = scratch.add(typed);
            assert_eq!(result, Err(message.to_string()));
            assert_eq!(fs::read_to_string(scratch.lots_path()).unwrap(), ONE_LOT);
        }
    }

    #[test]
    fn running_out_of_input_aborts() {
        let scratch = Scratch::with_lots("end-of-input", ONE_LOT);
        let (result, _) = scratch.add("\nBKSY\n");
        assert_eq!(result, Err("aborted".to_string()));
    }

    #[test]
    fn a_file_that_cannot_be_read_as_lots_says_which_file() {
        let scratch = Scratch::with_lots("unreadable", "not json");
        let (result, _) = scratch.add("");
        let message = result.unwrap_err();
        let expected = format!("couldn't read {}: ", scratch.lots_path().display());
        assert!(message.starts_with(&expected), "{message}");
    }
}
