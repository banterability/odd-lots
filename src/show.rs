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
    let fetch_quote = |symbol: &str| finnhub::last_quote(symbol, &token, finnhub::get);
    let fetch_range = |symbol: &str| finnhub::year_range(symbol, &token, finnhub::get);
    let (mut app, warnings) =
        start(lots, fetch_quote, fetch_range, now()).map_err(|errors| errors.join("\n"))?;
    for warning in warnings {
        eprintln!("{warning}");
    }

    ratatui::run(|terminal| event_loop(terminal, &mut app, fetch_quote))?;
    Ok(())
}

/// Fetches a quote and a 52-week range for every symbol at once. The view
/// can't open without every quote, so a missing one is an error. A missing
/// range only costs a symbol its price bar, so those come back as warnings.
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
    fetch_quote: impl Fn(&str) -> Result<Quote, finnhub::Error> + Sync,
) -> io::Result<()> {
    loop {
        terminal.draw(|frame| view::render(frame, app))?;

        // The frame just drawn says what's under way. Keys pressed meanwhile
        // wait until it's done.
        if let Some(request) = app.request.take() {
            match request {
                Request::Refresh => {
                    let fetched = finnhub::for_all(&app.symbols(), &fetch_quote);
                    app.refreshed(fetched, now());
                }
            }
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

fn now() -> DateTime {
    ZonedDateTime::now().datetime()
}

#[cfg(test)]
mod tests {
    use std::sync::{Condvar, Mutex};
    use std::time::Duration;

    use jiff::civil::datetime;

    use super::*;
    use crate::test_support::{asts, bksy, dec, quote, security};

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
