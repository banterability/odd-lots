use std::collections::HashMap;

use jiff::civil::{Date, DateTime, Time};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rust_decimal::Decimal;

use crate::finnhub::{self, Quote};
use crate::lots;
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

/// What the status line is asking for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Prompt {
    /// The modelled price being typed for the selected symbol.
    Modelled(String),
}

impl Prompt {
    fn text_mut(&mut self) -> &mut String {
        match self {
            Prompt::Modelled(text) => text,
        }
    }
}

/// Work the app can't do itself because it touches the network. The loop
/// that owns the terminal carries it out and hands back the result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Refresh,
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
    pub messages: Vec<String>,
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
                prompt.text_mut().pop();
            }
            KeyCode::Enter => match self.prompt.take() {
                Some(Prompt::Modelled(input)) => self.set_modelled(input),
                None => {}
            },
            KeyCode::Char(character) if !chorded => prompt.text_mut().push(character),
            _ => {}
        }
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
    use jiff::civil::datetime;
    use ratatui::crossterm::event::KeyCode::{
        self, Backspace, Char, Down, Enter, Esc, PageDown, PageUp, Up,
    };
    use ratatui::crossterm::event::KeyModifiers;

    use super::*;
    use crate::test_support::{asts, bksy, dec, quote, quotes, security};

    const NOW: DateTime = datetime(2026, 11, 12, 10, 10, 12, 0);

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
            None => None,
        }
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
