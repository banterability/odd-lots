use std::collections::HashMap;
use std::error::Error;
use std::io::{self, IsTerminal};
use std::path::Path;
use std::{env, thread};

use jiff::ZonedDateTime;
use jiff::civil::DateTime;
use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{self, Event, KeyEventKind};

use crate::app::{App, Outcome, Request};
use crate::finnhub::{self, Quote};
use crate::lots::{self, Security};
use crate::portfolio::YearRange;
use crate::view;

pub fn run(path: &Path) -> Result<(), Box<dyn Error>> {
    if !(io::stdin().is_terminal() && io::stdout().is_terminal()) {
        return Err("oddlots needs a terminal".into());
    }
    let token = env::var("FINNHUB_API_KEY")
        .map_err(|_| "set FINNHUB_API_KEY to fetch prices from Finnhub")?;
    let lots = if path.exists() {
        lots::read(path)?
    } else {
        Vec::new()
    };

    if !lots.is_empty() {
        println!("Fetching prices...");
    }
    let get = |path: &str, params: &[(&str, &str)]| finnhub::get(path, params, &token);
    let fetch_quote = |symbol: &str| finnhub::last_quote(symbol, get);
    let fetch_range = |symbol: &str| finnhub::year_range(symbol, get);
    let (mut app, warnings) =
        start(lots, fetch_quote, fetch_range, now()).map_err(|errors| errors.join("\n"))?;
    for warning in warnings {
        eprintln!("{warning}");
    }

    ratatui::run(|terminal| event_loop(terminal, &mut app, path, fetch_quote, fetch_range))?;
    Ok(())
}

fn start(
    lots: Vec<Security>,
    fetch_quote: impl Fn(&str) -> Result<Quote, finnhub::Error> + Sync,
    fetch_range: impl Fn(&str) -> Result<YearRange, finnhub::Error> + Sync,
    now: DateTime,
) -> Result<(App, Vec<String>), Vec<String>> {
    if let Some(empty) = lots
        .iter()
        .find(|security| security.transactions.is_empty())
    {
        return Err(vec![format!("{} has no lots", empty.symbol)]);
    }

    let symbols: Vec<&str> = lots
        .iter()
        .map(|security| security.symbol.as_str())
        .collect();
    let (quotes, ranges) = thread::scope(|scope| {
        let quotes = scope.spawn(|| finnhub::for_all(&symbols, &fetch_quote));
        let ranges = finnhub::for_all(&symbols, &fetch_range);
        (quotes.join().expect("fetching doesn't panic"), ranges)
    });
    let (quotes, errors) = split(quotes);
    let (ranges, warnings) = split(ranges);
    if !errors.is_empty() {
        return Err(errors.into_iter().chain(warnings).collect());
    }
    Ok((App::new(lots, quotes, ranges, now), warnings))
}

fn split<T>(
    fetched: Vec<(String, Result<T, finnhub::Error>)>,
) -> (HashMap<String, T>, Vec<String>) {
    let mut found = HashMap::new();
    let mut messages = Vec::new();
    for (symbol, result) in fetched {
        match result {
            Ok(value) => {
                found.insert(symbol, value);
            }
            Err(error) => messages.push(error.to_string()),
        }
    }
    (found, messages)
}

fn event_loop(
    terminal: &mut DefaultTerminal,
    app: &mut App,
    path: &Path,
    fetch_quote: impl Fn(&str) -> Result<Quote, finnhub::Error> + Sync,
    fetch_range: impl Fn(&str) -> Result<YearRange, finnhub::Error> + Sync,
) -> io::Result<()> {
    loop {
        terminal.draw(|frame| view::render(frame, app, path))?;

        // The frame just drawn says what's under way. Keys pressed meanwhile
        // wait until it's done.
        if let Some(request) = app.request.take() {
            perform(request, app, path, &fetch_quote, &fetch_range, now());
            continue;
        }

        // Anything but a key press, a resize included, is answered by
        // drawing again.
        if let Event::Key(key) = event::read()?
            && key.kind == KeyEventKind::Press
            && app.handle_key(key) == Outcome::Quit
        {
            return Ok(());
        }
    }
}

fn perform(
    request: Request,
    app: &mut App,
    path: &Path,
    fetch_quote: &(impl Fn(&str) -> Result<Quote, finnhub::Error> + Sync),
    fetch_range: &(impl Fn(&str) -> Result<YearRange, finnhub::Error> + Sync),
    now: DateTime,
) {
    match request {
        Request::Refresh => {
            let fetched = finnhub::for_all(&app.symbols(), fetch_quote);
            app.refreshed(fetched, now);
        }
        Request::LookUp(symbol) => {
            let (quote, range) = thread::scope(|scope| {
                let quote = scope.spawn(|| fetch_quote(&symbol));
                let range = fetch_range(&symbol);
                (quote.join().expect("fetching doesn't panic"), range)
            });
            app.looked_up(&symbol, quote, range);
        }
        Request::Save { symbol, lot } => {
            let written = lots::add(path, &symbol, lot.clone());
            app.saved(&symbol, lot, written);
        }
        Request::Reveal => app.revealed(reveal(path)),
    }
}

fn reveal(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("{} doesn't exist yet", path.display()));
    }
    show_in_finder(path)
}

#[cfg(target_os = "macos")]
fn show_in_finder(path: &Path) -> Result<(), String> {
    let output = std::process::Command::new("open")
        .arg("-R")
        .arg(path)
        .output()
        .map_err(|error| format!("couldn't run open: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(match stderr.trim() {
        "" => format!("open failed with {}", output.status),
        reason => reason.to_string(),
    })
}

#[cfg(not(target_os = "macos"))]
fn show_in_finder(_path: &Path) -> Result<(), String> {
    Err("o only works on macOS".to_string())
}

fn now() -> DateTime {
    ZonedDateTime::now().datetime()
}

#[cfg(test)]
mod tests {
    use std::sync::{Condvar, Mutex};
    use std::time::Duration;

    use jiff::civil::datetime;

    use super::*;
    use std::fs;

    use ratatui::crossterm::event::KeyCode;

    use crate::app::{Prompt, Step};
    use crate::test_support::{Scratch, asts, bksy, dec, quote, security};

    const NOW: DateTime = datetime(2026, 11, 12, 10, 10, 12, 0);

    fn a_quote(symbol: &str) -> Result<Quote, finnhub::Error> {
        Ok(quote(if symbol == "ASTS" { "35.98" } else { "23.53" }))
    }

    fn a_range(_symbol: &str) -> Result<YearRange, finnhub::Error> {
        Ok(YearRange {
            high: dec("120"),
            low: dec("15"),
        })
    }

    fn no_price(symbol: &str) -> finnhub::Error {
        finnhub::Error::NoPrice {
            symbol: symbol.to_string(),
        }
    }

    fn no_range(symbol: &str) -> finnhub::Error {
        finnhub::Error::NoYearRange {
            symbol: symbol.to_string(),
        }
    }

    #[test]
    fn start_fetches_a_quote_and_a_52_week_range_for_every_symbol() {
        let (app, warnings) = start(vec![asts(), bksy()], a_quote, a_range, NOW).unwrap();
        assert_eq!(warnings, Vec::<String>::new());
        let fetched: Vec<_> = app
            .portfolio
            .positions
            .iter()
            .map(|position| {
                let range = position.year_range.map(|range| range.high);
                (position.symbol.as_str(), position.current_price, range)
            })
            .collect();
        assert_eq!(
            fetched,
            [
                ("ASTS", dec("35.98"), Some(dec("120"))),
                ("BKSY", dec("23.53"), Some(dec("120"))),
            ]
        );
    }

    #[test]
    fn start_goes_ahead_without_a_52_week_range() {
        let ranges = |symbol: &str| match symbol {
            "BKSY" => Err(no_range(symbol)),
            _ => a_range(symbol),
        };
        let (app, warnings) = start(vec![asts(), bksy()], a_quote, ranges, NOW).unwrap();
        assert_eq!(warnings, ["no 52-week range for BKSY from Finnhub"]);
        let has_range: Vec<bool> = app
            .portfolio
            .positions
            .iter()
            .map(|position| position.year_range.is_some())
            .collect();
        assert_eq!(has_range, [true, false]);
    }

    #[test]
    fn start_needs_every_quote() {
        let quotes = |symbol: &str| match symbol {
            "BKSY" => Err(no_price(symbol)),
            _ => a_quote(symbol),
        };
        let errors = start(vec![asts(), bksy()], quotes, a_range, NOW).unwrap_err();
        assert_eq!(errors, ["no price for BKSY from Finnhub"]);
    }

    #[test]
    fn start_reports_missing_ranges_alongside_missing_quotes() {
        let quotes = |symbol: &str| Err(no_price(symbol));
        let ranges = |symbol: &str| Err(no_range(symbol));
        let errors = start(vec![asts()], quotes, ranges, NOW).unwrap_err();
        assert_eq!(
            errors,
            [
                "no price for ASTS from Finnhub",
                "no 52-week range for ASTS from Finnhub",
            ]
        );
    }

    fn unfetched(symbol: &str) -> Result<Quote, finnhub::Error> {
        panic!("fetched {symbol} when there was nothing to show")
    }

    #[test]
    fn start_opens_with_no_lots_and_fetches_nothing() {
        let (app, warnings) = start(vec![], unfetched, a_range, NOW).unwrap();
        assert_eq!(app.portfolio.positions, []);
        assert_eq!(warnings, Vec::<String>::new());
    }

    #[test]
    fn start_refuses_a_symbol_that_has_no_lots() {
        let empty = vec![asts(), security("BKSY", &[])];
        let errors = start(empty, unfetched, a_range, NOW).unwrap_err();
        assert_eq!(errors, ["BKSY has no lots"]);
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

    fn open(scratch: &Scratch) -> App {
        let path = scratch.lots_path();
        let lots = if path.exists() {
            lots::read(&path).unwrap()
        } else {
            Vec::new()
        };
        start(lots, a_quote, a_range, NOW).unwrap().0
    }

    fn press(
        app: &mut App,
        scratch: &Scratch,
        fetch_quote: impl Fn(&str) -> Result<Quote, finnhub::Error> + Sync,
        keys: &[KeyCode],
    ) {
        for &key in keys {
            app.handle_key(key.into());
            while let Some(request) = app.request.take() {
                let path = scratch.lots_path();
                perform(request, app, &path, &fetch_quote, &a_range, NOW);
            }
        }
    }

    fn typing(text: &str) -> Vec<KeyCode> {
        text.chars().map(KeyCode::Char).collect()
    }

    fn lots_in_file(scratch: &Scratch) -> Vec<(String, Vec<String>)> {
        lots::read(&scratch.lots_path())
            .unwrap()
            .into_iter()
            .map(|security| {
                let lots = security.transactions.iter().map(|lot| {
                    let price = lot.price.normalize();
                    format!("{} {} @ {price}", lot.date, lot.shares)
                });
                (security.symbol, lots.collect())
            })
            .collect()
    }

    fn held(app: &App) -> Vec<(&str, u32)> {
        app.portfolio
            .positions
            .iter()
            .map(|position| (position.symbol.as_str(), position.shares))
            .collect()
    }

    #[test]
    fn a_refresh_fetches_a_quote_for_every_symbol() {
        let scratch = Scratch::with_lots("refresh", ONE_LOT);
        let mut app = open(&scratch);
        let risen = |_: &str| Ok(quote("50"));
        press(&mut app, &scratch, risen, &[KeyCode::Char('r')]);
        assert_eq!(app.portfolio.positions[0].current_price, dec("50"));
        assert_eq!(app.request, None);
    }

    #[test]
    fn o_without_a_lots_file_says_so() {
        let scratch = Scratch::new("reveal-missing");
        let mut app = open(&scratch);
        press(&mut app, &scratch, a_quote, &[KeyCode::Char('o')]);
        let expected = format!("{} doesn't exist yet", scratch.lots_path().display());
        assert_eq!(app.errors, [expected]);
        assert_eq!(app.request, None);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn o_only_works_on_macos() {
        let scratch = Scratch::with_lots("reveal-elsewhere", ONE_LOT);
        let mut app = open(&scratch);
        press(&mut app, &scratch, a_quote, &[KeyCode::Char('o')]);
        assert_eq!(app.errors, ["o only works on macOS"]);
    }

    #[test]
    fn a_lot_added_in_the_view_is_written_to_the_file_and_shown() {
        let scratch = Scratch::with_lots("add-in-view", ONE_LOT);
        let mut app = open(&scratch);
        let mut keys = vec![KeyCode::Char('a'), KeyCode::Enter, KeyCode::Enter];
        keys.extend(typing("40.125"));
        keys.push(KeyCode::Enter);
        keys.extend(typing("5"));
        keys.push(KeyCode::Enter);
        press(&mut app, &scratch, a_quote, &keys);

        assert_eq!(
            lots_in_file(&scratch),
            [(
                "ASTS".to_string(),
                vec![
                    "2026-07-01 10 @ 86.2".to_string(),
                    "2026-11-12 5 @ 40.125".to_string(),
                ]
            )]
        );
        assert_eq!(held(&app), [("ASTS", 15)]);
        assert_eq!(
            app.notice.as_deref(),
            Some("added 5 ASTS @ $40.125 on 2026-11-12")
        );
        assert_eq!(app.prompt, None);
    }

    #[test]
    fn a_new_symbol_is_looked_up_then_saved_with_the_price_found() {
        let scratch = Scratch::with_lots("add-new-symbol", ONE_LOT);
        let mut app = open(&scratch);
        let mut keys = vec![KeyCode::Char('a'), KeyCode::Enter];
        keys.extend(typing("bksy"));
        keys.push(KeyCode::Enter);
        keys.extend(typing("26.8"));
        keys.push(KeyCode::Enter);
        keys.extend(typing("10"));
        keys.push(KeyCode::Enter);
        press(&mut app, &scratch, a_quote, &keys);

        assert_eq!(held(&app), [("ASTS", 10), ("BKSY", 10)]);
        let added = app.position().unwrap();
        assert_eq!(added.symbol, "BKSY");
        assert_eq!(added.current_price, dec("23.53"));
        assert_eq!(added.year_range.map(|range| range.high), Some(dec("120")));
        assert_eq!(lots_in_file(&scratch).len(), 2);
    }

    #[test]
    fn a_symbol_with_no_price_is_never_written() {
        let scratch = Scratch::with_lots("add-unknown-symbol", ONE_LOT);
        let mut app = open(&scratch);
        let only_asts = |symbol: &str| match symbol {
            "ASTS" => a_quote(symbol),
            _ => Err(no_price(symbol)),
        };
        let mut keys = vec![KeyCode::Char('a'), KeyCode::Enter];
        keys.extend(typing("zzzz"));
        keys.push(KeyCode::Enter);
        keys.extend(typing("26.8"));
        keys.push(KeyCode::Enter);
        press(&mut app, &scratch, only_asts, &keys);

        assert_eq!(scratch.lots_file(), ONE_LOT);
        assert_eq!(held(&app), [("ASTS", 10)]);
        let Some(Prompt::Add(adding)) = &app.prompt else {
            panic!("the symbol should still be asked for");
        };
        assert!(matches!(adding.step, Step::Symbol { .. }), "{adding:?}");
    }

    #[test]
    fn the_first_lot_creates_the_file() {
        let scratch = Scratch::new("add-first-lot");
        let mut app = open(&scratch);
        assert_eq!(held(&app), []);

        let mut keys = vec![KeyCode::Char('a')];
        keys.extend(typing("2026-07-01"));
        keys.push(KeyCode::Enter);
        keys.extend(typing("asts"));
        keys.push(KeyCode::Enter);
        keys.extend(typing("86.2"));
        keys.push(KeyCode::Enter);
        keys.extend(typing("10"));
        keys.push(KeyCode::Enter);
        press(&mut app, &scratch, a_quote, &keys);

        assert_eq!(scratch.lots_file(), ONE_LOT);
        assert_eq!(held(&app), [("ASTS", 10)]);
    }

    #[test]
    fn a_change_made_to_the_file_while_the_view_is_open_is_kept() {
        let scratch = Scratch::with_lots("add-after-hand-edit", ONE_LOT);
        let mut app = open(&scratch);
        let hand_edited = lots::to_json(&[asts(), bksy()]);
        fs::write(scratch.lots_path(), hand_edited).unwrap();

        let mut keys = vec![KeyCode::Char('a'), KeyCode::Enter, KeyCode::Enter];
        keys.extend(typing("40"));
        keys.push(KeyCode::Enter);
        keys.extend(typing("5"));
        keys.push(KeyCode::Enter);
        press(&mut app, &scratch, a_quote, &keys);

        let in_file: Vec<(String, usize)> = lots_in_file(&scratch)
            .into_iter()
            .map(|(symbol, lots)| (symbol, lots.len()))
            .collect();
        assert_eq!(
            in_file,
            [("ASTS".to_string(), 3), ("BKSY".to_string(), 1)],
            "the hand-added lots are still there, with the new one"
        );
        assert_eq!(
            held(&app),
            [("ASTS", 15)],
            "the view shows what it had, with the new one"
        );
    }

    #[test]
    fn a_lot_that_cannot_be_written_is_reported_and_not_shown() {
        let scratch = Scratch::new("add-unwritable");
        let in_the_way = scratch.lots_path().parent().unwrap().to_path_buf();
        fs::write(in_the_way, "a file where the directory should be").unwrap();
        let mut app = start(vec![], a_quote, a_range, NOW).unwrap().0;

        let mut keys = vec![KeyCode::Char('a'), KeyCode::Enter];
        keys.extend(typing("asts"));
        keys.push(KeyCode::Enter);
        keys.extend(typing("86.2"));
        keys.push(KeyCode::Enter);
        keys.extend(typing("10"));
        keys.push(KeyCode::Enter);
        press(&mut app, &scratch, a_quote, &keys);

        assert_eq!(held(&app), []);
        assert_eq!(app.notice, None);
        let expected = format!("couldn't write {}: ", scratch.lots_path().display());
        assert!(app.errors[0].starts_with(&expected), "{:?}", app.errors);
    }

    #[test]
    fn start_fetches_everything_at_once() {
        // Each fetch waits for all four to be under way, for up to a second,
        // and fails if they never are.
        let under_way = Mutex::new(0);
        let another = Condvar::new();
        let overlapped = |symbol: &str| {
            let mut count = under_way.lock().unwrap();
            *count += 1;
            another.notify_all();
            let (count, _) = another
                .wait_timeout_while(count, Duration::from_secs(1), |count| *count < 4)
                .unwrap();
            *count == 4 || panic!("{symbol} was fetched on its own")
        };
        let quotes = |symbol: &str| {
            overlapped(symbol)
                .then(|| quote("10"))
                .ok_or(no_price(symbol))
        };
        let ranges = |symbol: &str| {
            overlapped(symbol);
            a_range(symbol)
        };
        let (_, warnings) = start(vec![asts(), bksy()], quotes, ranges, NOW).unwrap();
        assert_eq!(warnings, Vec::<String>::new());
    }
}
