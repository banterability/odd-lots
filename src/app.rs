use std::collections::HashMap;

use jiff::civil::{Date, DateTime, Time};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rust_decimal::Decimal;

use crate::finnhub::{self, Quote};
use crate::lots::{self, Lot};
use crate::money;
use crate::portfolio::{self, Portfolio, Position, YearRange};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    GainLoss,
    Symbol,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Continue,
    Quit,
}

/// What's being asked for: a modelled price in the status line, or a lot in a
/// box over the panes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Prompt {
    /// The modelled price being typed for the selected symbol.
    Modelled(String),
    Add(Adding),
}

impl Prompt {
    /// The answer being typed. Changing it withdraws the complaint about the
    /// answer before.
    fn typing(&mut self) -> &mut String {
        match self {
            Prompt::Modelled(text) => text,
            Prompt::Add(adding) => {
                adding.error = None;
                &mut adding.text
            }
        }
    }
}

/// A lot being added, one answer at a time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adding {
    pub step: Step,
    pub text: String,
    /// Why the last answer was turned down.
    pub error: Option<String>,
    /// What an empty answer means for the date, and for the symbol.
    pub today: Date,
    pub suggested: Option<String>,
}

impl Adding {
    fn ask(&mut self, step: Step) {
        self.step = step;
        self.text.clear();
        self.error = None;
    }
}

/// The question being asked, with the answers so far.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Date,
    Symbol {
        date: Date,
    },
    Price {
        date: Date,
        symbol: String,
    },
    Shares {
        date: Date,
        symbol: String,
        price: Decimal,
    },
}

/// Work the app can't do itself because it touches the network or the disk.
/// The loop that owns the terminal carries it out and hands back the result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Refresh,
    /// Find the price of a symbol that isn't in the portfolio yet.
    LookUp(String),
    Save {
        symbol: String,
        lot: Lot,
    },
}

#[derive(Debug)]
pub struct App {
    lots: Vec<lots::Security>,
    quotes: HashMap<String, Quote>,
    year_ranges: HashMap<String, YearRange>,
    modelled: HashMap<String, Decimal>,
    today: Date,
    pub portfolio: Portfolio,
    pub fetched_at: Time,
    /// The index of a position in the order of the sort.
    pub selected: usize,
    pub sort: Sort,
    pub prompt: Option<Prompt>,
    /// What went wrong, shown until the next thing is tried.
    pub messages: Vec<String>,
    /// What went right.
    pub notice: Option<String>,
    pub request: Option<Request>,
    /// The first row of the lot table on screen.
    pub lot_scroll: usize,
    /// How many rows of the lot table fitted when it was last drawn.
    pub lot_page: usize,
}

impl App {
    pub fn new(
        lots: Vec<lots::Security>,
        quotes: HashMap<String, Quote>,
        year_ranges: HashMap<String, YearRange>,
        now: DateTime,
    ) -> Self {
        let modelled = HashMap::new();
        let portfolio = build(&lots, &quotes, &year_ranges, &modelled, now.date());
        Self {
            lots,
            quotes,
            year_ranges,
            modelled,
            today: now.date(),
            portfolio,
            fetched_at: now.time(),
            selected: 0,
            sort: Sort::GainLoss,
            prompt: None,
            messages: Vec::new(),
            notice: None,
            request: None,
            lot_scroll: 0,
            lot_page: 1,
        }
    }

    pub fn positions(&self) -> Vec<&Position> {
        let mut positions: Vec<&Position> = self.portfolio.positions.iter().collect();
        positions.sort_by(|a, b| match self.sort {
            Sort::GainLoss => b
                .gain_loss
                .cmp(&a.gain_loss)
                .then_with(|| a.symbol.cmp(&b.symbol)),
            Sort::Symbol => a.symbol.cmp(&b.symbol),
        });
        positions
    }

    /// The selected position, or `None` when there are no lots yet.
    pub fn position(&self) -> Option<&Position> {
        self.positions().get(self.selected).copied()
    }

    pub fn symbols(&self) -> Vec<&str> {
        self.lots
            .iter()
            .map(|security| security.symbol.as_str())
            .collect()
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Outcome {
        // Raw mode hands Ctrl-C over as a key instead of interrupting.
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            return Outcome::Quit;
        }
        if self.prompt.is_some() {
            self.answer(key);
            return Outcome::Continue;
        }

        match key.code {
            KeyCode::Char('q') => return Outcome::Quit,
            KeyCode::Up | KeyCode::Char('k') => self.select(self.selected.saturating_sub(1)),
            KeyCode::Down | KeyCode::Char('j') => self.select(self.selected + 1),
            KeyCode::PageUp => self.lot_scroll = self.lot_scroll.saturating_sub(self.page()),
            KeyCode::PageDown => self.lot_scroll += self.page(),
            KeyCode::Char('r' | 'R') => self.request = Some(Request::Refresh),
            KeyCode::Char('s') => self.keeping_selection(|app| {
                app.sort = match app.sort {
                    Sort::GainLoss => Sort::Symbol,
                    Sort::Symbol => Sort::GainLoss,
                };
            }),
            KeyCode::Char('m') if self.position().is_some() => {
                self.prompt = Some(Prompt::Modelled(String::new()));
                self.messages.clear();
                self.notice = None;
            }
            KeyCode::Char('a') => {
                self.prompt = Some(Prompt::Add(Adding {
                    step: Step::Date,
                    text: String::new(),
                    error: None,
                    today: self.today,
                    suggested: self.position().map(|position| position.symbol.clone()),
                }));
                self.messages.clear();
                self.notice = None;
            }
            _ => {}
        }
        Outcome::Continue
    }

    /// Takes the result of fetching a quote for each symbol. A symbol whose
    /// quote failed keeps its last price.
    pub fn refreshed(
        &mut self,
        fetched: Vec<(String, Result<Quote, finnhub::Error>)>,
        now: DateTime,
    ) {
        self.keeping_selection(|app| {
            app.messages.clear();
            for (symbol, result) in fetched {
                match result {
                    Ok(quote) => {
                        app.quotes.insert(symbol, quote);
                    }
                    Err(error) => app.messages.push(error.to_string()),
                }
            }
            app.today = now.date();
            app.fetched_at = now.time();
            app.request = None;
            app.rebuild();
        });
    }

    fn select(&mut self, index: usize) {
        self.selected = index.min(self.lots.len().saturating_sub(1));
        self.lot_scroll = 0;
    }

    /// One row short of a page, so the last row stays in view as the first.
    fn page(&self) -> usize {
        self.lot_page.saturating_sub(1).max(1)
    }

    /// Applies a change that can reorder the summary, keeping the same symbol
    /// selected wherever it lands.
    fn keeping_selection(&mut self, change: impl FnOnce(&mut Self)) {
        let symbol = self.position().map(|position| position.symbol.clone());
        change(self);
        self.selected = self
            .positions()
            .iter()
            .position(|position| Some(&position.symbol) == symbol.as_ref())
            .unwrap_or(0);
    }

    /// Takes a key as part of the answer to the prompt.
    fn answer(&mut self, key: KeyEvent) {
        let Some(prompt) = &mut self.prompt else {
            return;
        };
        let chorded = key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        match key.code {
            KeyCode::Esc => self.prompt = None,
            KeyCode::Backspace => {
                prompt.typing().pop();
            }
            KeyCode::Enter => match self.prompt.take() {
                Some(Prompt::Modelled(input)) => self.set_modelled(input),
                Some(Prompt::Add(adding)) => self.prompt = self.advance(adding).map(Prompt::Add),
                None => {}
            },
            KeyCode::Char(character) if !chorded => prompt.typing().push(character),
            _ => {}
        }
    }

    /// Takes the answer to one question about a lot being added. Returns the
    /// next thing to ask, or `None` once there's a whole lot to save.
    fn advance(&mut self, mut adding: Adding) -> Option<Adding> {
        let answer = adding.text.trim().to_string();
        match adding.step.clone() {
            Step::Date => {
                let answer = if answer.is_empty() {
                    adding.today.to_string()
                } else {
                    answer
                };
                match answer.parse() {
                    Ok(date) => adding.ask(Step::Symbol { date }),
                    Err(_) => adding.error = Some(format!("not a date: {answer}")),
                }
            }
            Step::Symbol { date } => {
                let symbol = if answer.is_empty() {
                    adding.suggested.clone().unwrap_or_default()
                } else {
                    answer.to_uppercase()
                };
                if self.quotes.contains_key(&symbol) {
                    adding.ask(Step::Price { date, symbol });
                } else if !symbol.is_empty() {
                    // A symbol with no price can't be shown, so the question
                    // stays open until its price has been looked up.
                    adding.text.clone_from(&symbol);
                    self.request = Some(Request::LookUp(symbol));
                }
            }
            Step::Price { date, symbol } => match money::parse_price(&answer) {
                Some(price) => adding.ask(Step::Shares {
                    date,
                    symbol,
                    price,
                }),
                None if answer.is_empty() => {}
                None => adding.error = Some(format!("not a price: {answer}")),
            },
            Step::Shares {
                date,
                symbol,
                price,
            } => match answer.parse() {
                Ok(shares) if shares > 0 => {
                    let lot = Lot {
                        date,
                        price,
                        shares,
                    };
                    self.request = Some(Request::Save { symbol, lot });
                    return None;
                }
                _ if answer.is_empty() => {}
                _ => adding.error = Some(format!("not a number of shares: {answer}")),
            },
        }
        Some(adding)
    }

    /// Takes the result of looking up a symbol that isn't held yet. With a
    /// price it can be shown, so the lot goes on to its own price. Without
    /// one, the symbol is asked for again.
    pub fn looked_up(
        &mut self,
        symbol: &str,
        quote: Result<Quote, finnhub::Error>,
        range: Result<YearRange, finnhub::Error>,
    ) {
        self.request = None;
        match quote {
            Ok(quote) => {
                self.quotes.insert(symbol.to_string(), quote);
                if let Ok(range) = range {
                    self.year_ranges.insert(symbol.to_string(), range);
                }
                if let Some(Prompt::Add(adding)) = &mut self.prompt
                    && let Step::Symbol { date } = adding.step
                {
                    let symbol = symbol.to_string();
                    adding.ask(Step::Price { date, symbol });
                }
            }
            Err(error) => {
                if let Some(Prompt::Add(adding)) = &mut self.prompt {
                    adding.error = Some(error.to_string());
                }
            }
        }
    }

    /// Takes the result of writing a lot to the lots file. Once it's on disk
    /// it joins the portfolio, with its symbol selected so the lot is in view.
    pub fn saved(&mut self, symbol: &str, lot: Lot, written: Result<(), String>) {
        self.request = None;
        if let Err(error) = written {
            self.messages = vec![error];
            return;
        }

        self.notice = Some(format!(
            "added {} {symbol} @ {} on {}",
            lot.shares,
            money::full_price(lot.price),
            lot.date
        ));
        lots::insert(&mut self.lots, symbol, lot);
        self.rebuild();
        self.selected = self
            .positions()
            .iter()
            .position(|position| position.symbol == symbol)
            .unwrap_or(0);
        self.lot_scroll = 0;
    }

    /// An empty price clears the one that was set.
    fn set_modelled(&mut self, input: String) {
        let Some(symbol) = self.position().map(|position| position.symbol.clone()) else {
            return;
        };
        let typed = input.trim();
        if typed.strip_prefix('$').unwrap_or(typed).is_empty() {
            self.modelled.remove(&symbol);
        } else if let Some(price) = money::parse_price(typed) {
            self.modelled.insert(symbol, price);
        } else {
            self.messages = vec![format!("not a price: {input}")];
            return;
        }
        self.rebuild();
    }

    fn rebuild(&mut self) {
        self.portfolio = build(
            &self.lots,
            &self.quotes,
            &self.year_ranges,
            &self.modelled,
            self.today,
        );
    }
}

fn build(
    lots: &[lots::Security],
    quotes: &HashMap<String, Quote>,
    year_ranges: &HashMap<String, YearRange>,
    modelled: &HashMap<String, Decimal>,
    today: Date,
) -> Portfolio {
    let current_prices = quotes
        .iter()
        .map(|(symbol, quote)| (symbol.clone(), quote.price))
        .collect();
    let widened = year_ranges
        .iter()
        .filter_map(|(symbol, range)| {
            let quote = quotes.get(symbol)?;
            let range = range.including(quote.day_high, quote.day_low);
            Some((symbol.clone(), range))
        })
        .collect();
    portfolio::build(lots, &current_prices, &widened, modelled, today)
}

#[cfg(test)]
mod tests {
    use jiff::civil::{date, datetime};
    use ratatui::crossterm::event::KeyCode::{
        self, Backspace, Char, Down, Enter, Esc, PageDown, PageUp, Up,
    };
    use ratatui::crossterm::event::KeyModifiers;

    use super::*;
    use crate::test_support::{asts, bksy, dec, quote, quotes, security};

    const NOW: DateTime = datetime(2026, 11, 12, 10, 10, 12, 0);
    const TODAY: Date = date(2026, 11, 12);

    /// ASTS is down $364.95 and BKSY down $32.70, so BKSY sorts first by
    /// gain/loss and ASTS first by symbol.
    fn app() -> App {
        App::new(
            vec![asts(), bksy()],
            quotes(&[("ASTS", "35.98"), ("BKSY", "23.53")]),
            HashMap::new(),
            NOW,
        )
    }

    fn press(app: &mut App, keys: &[KeyCode]) -> Outcome {
        keys.iter()
            .map(|&key| app.handle_key(KeyEvent::from(key)))
            .last()
            .unwrap()
    }

    fn symbols(app: &App) -> Vec<&str> {
        app.positions()
            .iter()
            .map(|position| position.symbol.as_str())
            .collect()
    }

    fn selected(app: &App) -> &Position {
        app.position().unwrap()
    }

    /// What has been typed at the prompt, if one is open.
    fn typed(app: &App) -> Option<&str> {
        match &app.prompt {
            Some(Prompt::Modelled(text)) => Some(text),
            Some(Prompt::Add(adding)) => Some(&adding.text),
            None => None,
        }
    }

    fn adding(app: &App) -> &Adding {
        match &app.prompt {
            Some(Prompt::Add(adding)) => adding,
            other => panic!("not adding a lot: {other:?}"),
        }
    }

    fn type_in(app: &mut App, text: &str) {
        for character in text.chars() {
            app.handle_key(KeyEvent::from(Char(character)));
        }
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

    fn lot(date: Date, price: &str, shares: u32) -> Lot {
        Lot {
            date,
            price: dec(price),
            shares,
        }
    }

    #[test]
    fn a_asks_for_a_date_offering_today_and_the_selected_symbol() {
        let mut app = app();
        app.messages = vec!["couldn't fetch BKSY: timeout".to_string()];
        app.notice = Some("added 5 BKSY @ $22.00 on 2026-11-12".to_string());
        press(&mut app, &[Char('a')]);
        assert_eq!(
            adding(&app),
            &Adding {
                step: Step::Date,
                text: String::new(),
                error: None,
                today: TODAY,
                suggested: Some("BKSY".to_string()),
            }
        );
        assert_eq!(app.messages, Vec::<String>::new());
        assert_eq!(app.notice, None);
    }

    #[test]
    fn empty_answers_take_today_and_the_selected_symbol() {
        let mut app = app();
        press(&mut app, &[Char('a'), Enter]);
        assert_eq!(adding(&app).step, Step::Symbol { date: TODAY });
        press(&mut app, &[Enter]);
        let symbol = "BKSY".to_string();
        assert_eq!(
            adding(&app).step,
            Step::Price {
                date: TODAY,
                symbol
            }
        );
        assert_eq!(app.request, None, "BKSY already has a price");
    }

    #[test]
    fn a_typed_date_and_symbol_are_used_with_the_symbol_in_capitals() {
        let mut app = app();
        press(&mut app, &[Char('a')]);
        type_in(&mut app, " 2026-07-01 ");
        press(&mut app, &[Enter]);
        type_in(&mut app, "asts");
        press(&mut app, &[Enter]);
        assert_eq!(
            adding(&app).step,
            Step::Price {
                date: date(2026, 7, 1),
                symbol: "ASTS".to_string(),
            }
        );
        assert_eq!(typed(&app), Some(""));
    }

    #[test]
    fn a_bad_answer_is_asked_again_with_the_reason_until_it_is_changed() {
        let mut app = app();
        press(&mut app, &[Char('a')]);
        type_in(&mut app, "tomorrow");
        press(&mut app, &[Enter]);
        assert_eq!(adding(&app).step, Step::Date);
        assert_eq!(adding(&app).error.as_deref(), Some("not a date: tomorrow"));
        assert_eq!(typed(&app), Some("tomorrow"));

        press(&mut app, &[Backspace]);
        assert_eq!(adding(&app).error, None);
        assert_eq!(typed(&app), Some("tomorro"));
    }

    #[test]
    fn a_bad_price_or_number_of_shares_is_asked_again() {
        let mut app = app();
        press(&mut app, &[Char('a'), Enter, Enter]);
        for bad_price in ["abc", "-22"] {
            type_in(&mut app, bad_price);
            press(&mut app, &[Enter]);
            let reason = format!("not a price: {bad_price}");
            assert_eq!(adding(&app).error.as_deref(), Some(reason.as_str()));
            for _ in bad_price.chars() {
                press(&mut app, &[Backspace]);
            }
        }

        type_in(&mut app, "$22");
        press(&mut app, &[Enter]);
        for bad_shares in ["five", "0", "2.5"] {
            type_in(&mut app, bad_shares);
            press(&mut app, &[Enter]);
            let reason = format!("not a number of shares: {bad_shares}");
            assert_eq!(adding(&app).error.as_deref(), Some(reason.as_str()));
            for _ in bad_shares.chars() {
                press(&mut app, &[Backspace]);
            }
        }
        assert_eq!(app.request, None);
    }

    #[test]
    fn an_empty_answer_with_nothing_to_fall_back_on_is_asked_again() {
        let mut app = app();
        press(&mut app, &[Char('a'), Enter, Enter, Enter]);
        assert!(matches!(adding(&app).step, Step::Price { .. }));
        assert_eq!(adding(&app).error, None);

        type_in(&mut app, "22");
        press(&mut app, &[Enter, Enter]);
        assert!(matches!(adding(&app).step, Step::Shares { .. }));
        assert_eq!(adding(&app).error, None);
    }

    #[test]
    fn the_last_answer_asks_for_the_lot_to_be_saved() {
        let mut app = app();
        press(&mut app, &[Char('a'), Enter, Enter]);
        type_in(&mut app, "10.835");
        press(&mut app, &[Enter]);
        type_in(&mut app, "5");
        press(&mut app, &[Enter]);
        assert_eq!(app.prompt, None);
        assert_eq!(
            app.request,
            Some(Request::Save {
                symbol: "BKSY".to_string(),
                lot: lot(TODAY, "10.835", 5),
            })
        );
    }

    #[test]
    fn escape_abandons_the_lot() {
        let mut app = app();
        press(&mut app, &[Char('a'), Enter, Enter]);
        type_in(&mut app, "22");
        press(&mut app, &[Esc]);
        assert_eq!(app.prompt, None);
        assert_eq!(app.request, None);
    }

    #[test]
    fn a_symbol_not_held_yet_is_looked_up_before_anything_else_is_asked() {
        let mut app = app();
        press(&mut app, &[Char('a'), Enter]);
        type_in(&mut app, "rklb");
        press(&mut app, &[Enter]);
        assert_eq!(app.request, Some(Request::LookUp("RKLB".to_string())));
        assert_eq!(adding(&app).step, Step::Symbol { date: TODAY });
        assert_eq!(typed(&app), Some("RKLB"));
    }

    #[test]
    fn a_symbol_with_a_price_goes_on_to_the_price() {
        let mut app = app();
        press(&mut app, &[Char('a'), Enter]);
        type_in(&mut app, "RKLB");
        press(&mut app, &[Enter]);
        app.looked_up("RKLB", Ok(quote("48.1")), Err(no_range("RKLB")));
        assert_eq!(app.request, None);
        assert_eq!(
            adding(&app).step,
            Step::Price {
                date: TODAY,
                symbol: "RKLB".to_string(),
            }
        );
        assert_eq!(adding(&app).error, None);
    }

    #[test]
    fn a_symbol_with_no_price_is_asked_for_again() {
        let mut app = app();
        press(&mut app, &[Char('a'), Enter]);
        type_in(&mut app, "ZZZZ");
        press(&mut app, &[Enter]);
        app.looked_up("ZZZZ", Err(no_price("ZZZZ")), Err(no_range("ZZZZ")));
        assert_eq!(app.request, None);
        assert_eq!(adding(&app).step, Step::Symbol { date: TODAY });
        assert_eq!(
            adding(&app).error.as_deref(),
            Some("no price for ZZZZ from Finnhub")
        );
        assert_eq!(typed(&app), Some("ZZZZ"));
    }

    #[test]
    fn a_saved_lot_joins_the_portfolio_with_its_symbol_selected() {
        let mut app = app();
        press(&mut app, &[Char('s')]);
        assert_eq!(selected(&app).symbol, "BKSY");
        app.lot_scroll = 4;

        app.saved("ASTS", lot(date(2026, 9, 1), "40", 5), Ok(()));
        assert_eq!(app.request, None);
        let position = selected(&app);
        assert_eq!(position.symbol, "ASTS");
        assert_eq!(position.shares, 40);
        let dates: Vec<String> = position
            .lots
            .iter()
            .map(|lot| lot.date.to_string())
            .collect();
        assert_eq!(dates, ["2026-07-01", "2026-09-01", "2026-11-05"]);
        assert_eq!(app.lot_scroll, 0);
        assert_eq!(
            app.notice.as_deref(),
            Some("added 5 ASTS @ $40.00 on 2026-09-01")
        );
    }

    #[test]
    fn a_saved_lot_for_a_new_symbol_adds_a_position_at_the_price_looked_up() {
        let mut app = app();
        let range = YearRange {
            high: dec("60"),
            low: dec("20"),
        };
        app.looked_up("RKLB", Ok(quote("48.1")), Ok(range));
        app.saved("RKLB", lot(TODAY, "50.255", 2), Ok(()));
        assert_eq!(symbols(&app), ["RKLB", "BKSY", "ASTS"]);
        let position = selected(&app);
        assert_eq!(position.symbol, "RKLB");
        assert_eq!(position.current_price, dec("48.1"));
        assert_eq!(position.year_range, Some(range));
        assert_eq!(app.symbols(), ["ASTS", "BKSY", "RKLB"]);
        assert_eq!(
            app.notice.as_deref(),
            Some("added 2 RKLB @ $50.255 on 2026-11-12")
        );
    }

    #[test]
    fn a_lot_that_could_not_be_saved_is_reported_and_left_out() {
        let mut app = app();
        let failure = "couldn't write data/lots.json: disk full".to_string();
        app.saved("ASTS", lot(TODAY, "40", 5), Err(failure.clone()));
        assert_eq!(app.request, None);
        assert_eq!(app.messages, [failure]);
        assert_eq!(app.notice, None);
        assert_eq!(selected(&app).symbol, "BKSY");
        assert_eq!(app.portfolio.positions[0].shares, 35);
    }

    #[test]
    fn the_first_lot_can_be_added_when_there_are_none() {
        let mut app = App::new(vec![], HashMap::new(), HashMap::new(), NOW);
        press(&mut app, &[Char('a')]);
        assert_eq!(adding(&app).suggested, None);

        press(&mut app, &[Enter, Enter]);
        assert_eq!(
            adding(&app).step,
            Step::Symbol { date: TODAY },
            "there's no symbol to fall back on"
        );
        type_in(&mut app, "rklb");
        press(&mut app, &[Enter]);
        app.looked_up("RKLB", Ok(quote("48.1")), Err(no_range("RKLB")));
        type_in(&mut app, "50");
        press(&mut app, &[Enter]);
        type_in(&mut app, "2");
        press(&mut app, &[Enter]);
        let Some(Request::Save { symbol, lot }) = app.request.take() else {
            panic!("nothing to save");
        };
        app.saved(&symbol, lot, Ok(()));
        assert_eq!(selected(&app).symbol, "RKLB");
        assert_eq!(selected(&app).shares, 2);
    }

    fn modelled_price(position: &Position) -> Option<Decimal> {
        position.modelled.map(|modelled| modelled.price)
    }

    #[test]
    fn positions_are_in_the_order_of_the_sort_with_ties_by_symbol() {
        let same = [("2026-07-01", "10", 1)];
        let mut app = App::new(
            vec![
                security("B", &same),
                security("D", &same),
                security("A", &same),
                security("C", &same),
            ],
            quotes(&[("A", "11"), ("B", "11"), ("C", "13"), ("D", "8")]),
            HashMap::new(),
            NOW,
        );
        assert_eq!(symbols(&app), ["C", "A", "B", "D"]);
        press(&mut app, &[Char('s')]);
        assert_eq!(symbols(&app), ["A", "B", "C", "D"]);
    }

    #[test]
    fn keys_are_harmless_when_there_are_no_lots() {
        let mut app = App::new(vec![], HashMap::new(), HashMap::new(), NOW);
        press(
            &mut app,
            &[Down, Up, PageDown, PageUp, Char('s'), Char('m'), Char('r')],
        );
        assert_eq!(app.selected, 0);
        assert_eq!(app.sort, Sort::Symbol);
        assert_eq!(app.prompt, None, "there is no symbol to model a price for");
        assert_eq!(app.request, Some(Request::Refresh));

        app.refreshed(vec![], NOW);
        assert_eq!(app.symbols(), Vec::<&str>::new());
    }

    #[test]
    fn the_selected_position_is_in_the_order_of_the_sort() {
        assert_eq!(selected(&app()).symbol, "BKSY");
    }

    #[test]
    fn symbols_are_in_the_order_of_the_lots_file() {
        assert_eq!(app().symbols(), ["ASTS", "BKSY"]);
    }

    #[test]
    fn down_and_up_move_the_selection_within_the_summary() {
        let mut app = app();
        press(&mut app, &[Up]);
        assert_eq!(app.selected, 0);
        press(&mut app, &[Down, Char('j'), Down]);
        assert_eq!(app.selected, 1);
        press(&mut app, &[Char('k')]);
        assert_eq!(app.selected, 0);
    }

    #[test]
    fn changing_selection_resets_the_scroll() {
        let mut app = app();
        app.lot_scroll = 5;
        press(&mut app, &[Down]);
        assert_eq!(app.lot_scroll, 0);
    }

    #[test]
    fn page_down_moves_one_row_short_of_a_page() {
        let mut app = app();
        app.lot_page = 4;
        press(&mut app, &[PageDown]);
        assert_eq!(app.lot_scroll, 3);
        press(&mut app, &[PageDown]);
        assert_eq!(app.lot_scroll, 6);
    }

    #[test]
    fn page_down_moves_a_row_when_only_one_fits() {
        let mut app = app();
        app.lot_page = 1;
        press(&mut app, &[PageDown]);
        assert_eq!(app.lot_scroll, 1);
    }

    #[test]
    fn page_up_stops_at_the_top() {
        let mut app = app();
        app.lot_page = 4;
        app.lot_scroll = 4;
        press(&mut app, &[PageUp]);
        assert_eq!(app.lot_scroll, 1);
        press(&mut app, &[PageUp]);
        assert_eq!(app.lot_scroll, 0);
    }

    #[test]
    fn q_quits() {
        assert_eq!(press(&mut app(), &[Char('q')]), Outcome::Quit);
        assert_eq!(press(&mut app(), &[Char('j')]), Outcome::Continue);
    }

    #[test]
    fn control_c_quits_even_while_modelling() {
        let control_c = KeyEvent::new(Char('c'), KeyModifiers::CONTROL);
        assert_eq!(app().handle_key(control_c), Outcome::Quit);

        let mut app = app();
        press(&mut app, &[Char('m')]);
        assert_eq!(app.handle_key(control_c), Outcome::Quit);
    }

    #[test]
    fn m_sets_a_modelled_price() {
        let mut app = app();
        press(
            &mut app,
            &[Char('m'), Char('$'), Char('4'), Char('0'), Enter],
        );
        assert_eq!(app.prompt, None);
        assert_eq!(modelled_price(selected(&app)), Some(dec("40")));
    }

    #[test]
    fn m_models_the_selected_symbol() {
        let mut app = app();
        press(&mut app, &[Down, Char('m'), Char('4'), Char('0'), Enter]);
        let modelled: Vec<_> = app.positions().into_iter().map(modelled_price).collect();
        assert_eq!(modelled, [None, Some(dec("40"))]);
    }

    #[test]
    fn m_clears_the_messages() {
        let mut app = app();
        app.messages = vec!["no price for ASTS from Finnhub".to_string()];
        press(&mut app, &[Char('m')]);
        assert_eq!(app.messages, Vec::<String>::new());
    }

    #[test]
    fn control_and_alt_keys_are_not_typed_into_the_modelled_price() {
        let mut app = app();
        press(&mut app, &[Char('m'), Char('4')]);
        app.handle_key(KeyEvent::new(Char('j'), KeyModifiers::CONTROL));
        app.handle_key(KeyEvent::new(Char('x'), KeyModifiers::ALT));
        app.handle_key(KeyEvent::new(Char('5'), KeyModifiers::SHIFT));
        assert_eq!(typed(&app), Some("45"));
    }

    #[test]
    fn typing_q_while_modelling_is_input_not_quit() {
        let mut app = app();
        assert_eq!(press(&mut app, &[Char('m'), Char('q')]), Outcome::Continue);
        assert_eq!(typed(&app), Some("q"));
    }

    #[test]
    fn backspace_removes_the_last_character() {
        let mut app = app();
        press(&mut app, &[Char('m'), Char('4'), Char('5'), Backspace]);
        assert_eq!(typed(&app), Some("4"));
    }

    #[test]
    fn escape_cancels_without_changing_the_price() {
        let mut app = app();
        press(&mut app, &[Char('m'), Char('4'), Esc]);
        assert_eq!(app.prompt, None);
        assert_eq!(modelled_price(selected(&app)), None);
    }

    #[test]
    fn enter_on_an_empty_input_clears_the_modelled_price() {
        let mut app = app();
        press(
            &mut app,
            &[Char('m'), Char('4'), Char('0'), Enter, Char('m'), Enter],
        );
        assert_eq!(modelled_price(selected(&app)), None);
    }

    #[test]
    fn an_invalid_price_leaves_it_unchanged_with_a_message() {
        let mut app = app();
        press(
            &mut app,
            &[
                Char('m'),
                Char('4'),
                Char('0'),
                Enter,
                Char('m'),
                Char('x'),
                Enter,
            ],
        );
        assert_eq!(app.prompt, None);
        assert_eq!(modelled_price(selected(&app)), Some(dec("40")));
        assert_eq!(app.messages, ["not a price: x"]);
    }

    #[test]
    fn s_switches_between_sorting_by_gain_loss_and_by_symbol() {
        let mut app = app();
        assert_eq!(app.sort, Sort::GainLoss);
        press(&mut app, &[Char('s')]);
        assert_eq!(app.sort, Sort::Symbol);
        press(&mut app, &[Char('s')]);
        assert_eq!(app.sort, Sort::GainLoss);
    }

    #[test]
    fn sorting_keeps_the_selected_symbol_selected() {
        let mut app = app();
        press(&mut app, &[Char('s')]);
        assert_eq!(selected(&app).symbol, "BKSY");
        assert_eq!(app.selected, 1);
    }

    #[test]
    fn sorting_by_gain_loss_ignores_modelled_prices() {
        let mut app = app();
        press(
            &mut app,
            &[Down, Char('m'), Char('1'), Char('0'), Char('0'), Enter],
        );
        assert_eq!(symbols(&app), ["BKSY", "ASTS"]);
    }

    #[test]
    fn r_marks_a_refresh_for_the_loop_to_run() {
        let mut app = app();
        press(&mut app, &[Char('r')]);
        assert_eq!(app.request, Some(Request::Refresh));
    }

    #[test]
    fn refresh_updates_prices_and_keeps_the_last_one_when_a_quote_fails() {
        let mut app = app();
        press(&mut app, &[Char('r')]);
        let timed_out = finnhub::Error::Fetch {
            what: "BKSY".to_string(),
            reason: "timeout".to_string(),
        };
        app.refreshed(
            vec![
                ("ASTS".to_string(), Ok(quote("40"))),
                ("BKSY".to_string(), Err(timed_out)),
            ],
            datetime(2026, 11, 12, 10, 15, 0, 0),
        );

        let prices: Vec<_> = app
            .portfolio
            .positions
            .iter()
            .map(|position| (position.symbol.as_str(), position.current_price))
            .collect();
        assert_eq!(prices, [("ASTS", dec("40")), ("BKSY", dec("23.53"))]);
        assert_eq!(app.messages, ["couldn't fetch BKSY: timeout"]);
        assert_eq!(app.fetched_at, jiff::civil::time(10, 15, 0, 0));
        assert_eq!(app.request, None);
    }

    #[test]
    fn refresh_keeps_the_selected_symbol_selected_when_the_order_changes() {
        let mut app = app();
        assert_eq!(selected(&app).symbol, "BKSY");
        app.refreshed(vec![("ASTS".to_string(), Ok(quote("100")))], NOW);
        assert_eq!(symbols(&app), ["ASTS", "BKSY"]);
        assert_eq!(selected(&app).symbol, "BKSY");
    }

    #[test]
    fn a_quote_widens_the_year_range_with_the_days_range() {
        let finnhub_range = YearRange {
            high: dec("120"),
            low: dec("28"),
        };
        let mut app = App::new(
            vec![asts()],
            quotes(&[("ASTS", "35.98")]),
            HashMap::from([("ASTS".to_string(), finnhub_range)]),
            NOW,
        );
        assert_eq!(selected(&app).year_range, Some(finnhub_range));

        let new_low = Quote {
            price: dec("27.5"),
            day_high: dec("29"),
            day_low: dec("27"),
        };
        app.refreshed(vec![("ASTS".to_string(), Ok(new_low))], NOW);
        assert_eq!(
            selected(&app).year_range,
            Some(YearRange {
                high: dec("120"),
                low: dec("27"),
            })
        );
    }
}
