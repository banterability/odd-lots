use std::cmp::{Ordering, Reverse};
use std::iter;
use std::path::Path;

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, Cell, Clear, HighlightSpacing, Padding, Paragraph, Row, Table, TableState,
};
use rust_decimal::{Decimal, RoundingStrategy};

use crate::app::{Adding, App, Prompt, Request, Sort, Step};
use crate::money::{self, Cents};
use crate::portfolio::{Label, Position, Term};

const GAIN: Color = Color::Green;
const LOSS: Color = Color::Red;
const PAID: Color = Color::Gray;
const FAINT: Color = Color::DarkGray;
const MODELLED: Color = Color::Rgb(245, 195, 68);
const SHADE: Color = Color::Indexed(236);
const HEADING: Style = Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD);
const GAP: u16 = 2;
const MARKER: &str = "▶ ";
const MARKER_WIDTH: u16 = 2;
const BAR_WIDTH: usize = 20;
const FIELD_WIDTH: usize = 10;
const QUESTIONS: [&str; 4] = ["Date", "Symbol", "Price", "Shares"];
const LABEL_WIDTH: usize = 8;
const ADDING_WIDTH: u16 = 56;

pub fn render(frame: &mut Frame, app: &mut App, path: &Path) {
    let [main_area, status_area] =
        Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(frame.area());
    let showing = if app.position().is_some() {
        render_panes(frame, app, main_area)
    } else {
        render_empty(frame, main_area, path);
        None
    };
    frame.render_widget(status(app, showing), status_area);
    if let Some(Prompt::Add(adding)) = &app.prompt {
        render_adding(frame, adding, app.request.as_ref(), main_area);
    }
}

fn render_empty(frame: &mut Frame, area: Rect, path: &Path) {
    let [hint_area, _] = Layout::vertical([Constraint::Length(4), Constraint::Min(0)]).areas(area);
    let hint = Paragraph::new(vec![
        Line::raw("No lots yet. Press a to add one to"),
        Line::raw(path.display().to_string()),
    ])
    .block(pane(Line::raw(" Summary ")));
    frame.render_widget(hint, hint_area);
}

fn render_panes(frame: &mut Frame, app: &mut App, area: Rect) -> Option<String> {
    let summary = summary(app);
    let [summary_area, detail_area] =
        Layout::vertical([Constraint::Length(summary.height() + 2), Constraint::Min(0)])
            .areas(area);
    let summary_pane = pane(Line::raw(" Summary "));
    let beside_marker = summary_pane
        .inner(summary_area)
        .width
        .saturating_sub(MARKER_WIDTH);
    let summary = summary
        .into_table(beside_marker)
        .block(summary_pane)
        .highlight_symbol(MARKER)
        .highlight_spacing(HighlightSpacing::Always);
    let mut selection = TableState::default().with_selected(app.selected);
    frame.render_stateful_widget(summary, summary_area, &mut selection);

    let position = app.position()?;
    let title = vec![
        Span::raw(" "),
        Span::styled(position.symbol.clone(), HEADING),
        Span::raw(" "),
    ];
    let detail_pane = pane(Line::from(title));
    let inner = detail_pane.inner(detail_area);
    frame.render_widget(detail_pane, detail_area);

    let prices = price_table(position);
    let lots = lot_table(position);
    let [totals_area, _, prices_area, _, lots_area] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(prices.height()),
        Constraint::Length(1),
        Constraint::Min(0),
    ])
    .areas(inner);
    frame.render_widget(totals(position), totals_area);
    frame.render_widget(prices.into_table(prices_area.width), prices_area);

    // A table pins its footer to the bottom of its area and shows blank space
    // when scrolled past its last row, so the area and the scroll are fitted
    // to the rows here.
    let rows = lots.rows.len();
    let visible = usize::from(lots_area.height.saturating_sub(2));
    let scroll = app.lot_scroll.min(rows.saturating_sub(visible));
    let lots_area = Rect {
        height: lots_area.height.min(lots.height()),
        ..lots_area
    };
    let mut offset = TableState::default().with_offset(scroll);
    let lots = lots.into_table(lots_area.width);
    frame.render_stateful_widget(lots, lots_area, &mut offset);
    let showing = match visible {
        _ if rows <= visible => None,
        0 => Some(format!("rows 0 of {rows}")),
        _ => Some(format!(
            "rows {}–{} of {rows}",
            scroll + 1,
            scroll + visible
        )),
    };

    app.lot_scroll = scroll;
    app.lot_page = visible;
    showing
}

fn pane(title: Line<'_>) -> Block<'_> {
    Block::bordered()
        .border_style(FAINT)
        .padding(Padding::horizontal(1))
        .title(title)
}

struct Column {
    align: Alignment,
    header: Line<'static>,
    total: Line<'static>,
}

impl Column {
    fn left(header: impl Into<Line<'static>>) -> Self {
        Self {
            align: Alignment::Left,
            header: header.into(),
            total: Line::default(),
        }
    }

    fn right(header: impl Into<Line<'static>>) -> Self {
        Self {
            align: Alignment::Right,
            ..Self::left(header)
        }
    }

    fn total(self, total: impl Into<Line<'static>>) -> Self {
        Self {
            total: total.into(),
            ..self
        }
    }
}

enum GridRow {
    Cells {
        cells: Vec<Line<'static>>,
        shaded: bool,
    },
    Divider(&'static str),
}

/// A table whose columns are as wide as their widest cell, which ratatui's
/// `Table` leaves to its caller to work out.
struct Grid {
    columns: Vec<Column>,
    rows: Vec<GridRow>,
    has_totals: bool,
}

impl Grid {
    fn height(&self) -> u16 {
        let lines = 1 + self.rows.len() + usize::from(self.has_totals);
        u16::try_from(lines).unwrap_or(u16::MAX)
    }

    fn widths(&self) -> Vec<u16> {
        let width = |index: usize, column: &Column| {
            let cells = self.rows.iter().filter_map(|row| match row {
                GridRow::Cells { cells, .. } => cells.get(index),
                GridRow::Divider(_) => None,
            });
            let widest = iter::once(&column.header)
                .chain(cells)
                .chain(iter::once(&column.total))
                .map(Line::width)
                .max()
                .unwrap_or(0);
            u16::try_from(widest).unwrap_or(u16::MAX)
        };
        self.columns
            .iter()
            .enumerate()
            .map(|(index, column)| width(index, column))
            .collect()
    }

    /// A table wider than `available` loses whole columns from the right:
    /// squeezing one instead would cut the front off a figure and leave it
    /// looking whole.
    fn fitted_widths(&self, available: u16) -> Vec<u16> {
        let mut widths = self.widths();
        let mut right_edge = 0u16;
        let mut fitting = 0;
        for (index, &width) in widths.iter().enumerate() {
            let gap = if index == 0 { 0 } else { GAP };
            right_edge = right_edge.saturating_add(gap).saturating_add(width);
            if right_edge > available {
                break;
            }
            fitting = index + 1;
        }

        widths.truncate(fitting.max(1));
        if fitting == 0 {
            widths.iter_mut().for_each(|width| *width = available);
        }
        widths
    }

    fn into_table(self, available: u16) -> Table<'static> {
        let widths = self.fitted_widths(available);
        let count = u16::try_from(widths.len()).unwrap_or(u16::MAX);
        let width = widths.iter().sum::<u16>() + GAP * count.saturating_sub(1);
        let aligns: Vec<Alignment> = self.columns.iter().map(|column| column.align).collect();
        let row = |cells: Vec<Line<'static>>| {
            let aligned = cells.into_iter().zip(&aligns).take(usize::from(count));
            Row::new(aligned.map(|(line, &align)| Cell::from(line.alignment(align))))
        };

        let rows: Vec<Row> = self
            .rows
            .into_iter()
            .map(|grid_row| match grid_row {
                GridRow::Cells { cells, shaded } if shaded => row(cells).bg(SHADE),
                GridRow::Cells { cells, .. } => row(cells),
                GridRow::Divider(label) => {
                    Row::new([Cell::from(divider(label, width)).column_span(count)])
                }
            })
            .collect();
        let (headers, totals): (Vec<_>, Vec<_>) = self
            .columns
            .into_iter()
            .map(|column| (column.header, column.total))
            .unzip();

        let table = Table::new(rows, widths.into_iter().map(Constraint::Length))
            .header(row(headers).bold())
            .column_spacing(GAP);
        if self.has_totals {
            table.footer(row(totals).bold())
        } else {
            table
        }
    }
}

fn divider(label: &str, width: u16) -> Line<'static> {
    let dashes = usize::from(width).saturating_sub(Line::raw(label).width() + 2);
    let before = dashes / 2;
    let rule = format!(
        "{} {label} {}",
        "-".repeat(before),
        "-".repeat(dashes - before)
    );
    Line::styled(rule, MODELLED)
}

fn text(content: impl Into<String>) -> Line<'static> {
    Line::raw(content.into())
}

fn amount(cents: Cents) -> Line<'static> {
    text(cents.to_string())
}

fn price(dollars: Decimal) -> Line<'static> {
    amount(Cents::from_dollars(dollars))
}

fn signed(cents: Cents) -> Span<'static> {
    let text = cents.signed();
    match cents.cmp(&Cents::default()) {
        Ordering::Less => Span::styled(text, LOSS),
        Ordering::Equal => Span::raw(text),
        Ordering::Greater => Span::styled(text, GAIN),
    }
}

fn summary(app: &App) -> Grid {
    let positions = app.positions();
    let portfolio = &app.portfolio;
    let bars: Vec<Option<Line>> = positions
        .iter()
        .map(|position| price_bar(position))
        .collect();
    let any_bar = bars.iter().any(Option::is_some);
    let sorted = |label: &str, sort: Sort, arrow: &str| {
        if app.sort == sort {
            text(format!("{label} {arrow}"))
        } else {
            text(label)
        }
    };

    let mut columns = vec![
        Column::left(sorted("Symbol", Sort::Symbol, "▴")).total("Total"),
        Column::right("Shares"),
        Column::right("Current"),
    ];
    if portfolio.modelled.is_some() {
        columns.push(Column::right("Modelled"));
    }
    columns.extend([
        Column::right("Value").total(amount(portfolio.value)),
        Column::right("Cost Basis").total(amount(portfolio.cost_basis)),
        Column::right(sorted("Gain/Loss", Sort::GainLoss, "▾")).total(signed(portfolio.gain_loss)),
    ]);
    if let Some(modelled) = portfolio.modelled {
        columns.extend([
            Column::right("Modelled Value").total(amount(modelled.value)),
            Column::right("Modelled G/L").total(signed(modelled.gain_loss)),
        ]);
    }
    if any_bar {
        columns.push(Column::left(""));
    }

    let rows = positions
        .iter()
        .zip(bars)
        .map(|(position, bar)| {
            let mut cells = vec![
                text(position.symbol.as_str()),
                text(money::with_commas(position.shares.into())),
                price(position.current_price),
            ];
            if portfolio.modelled.is_some() {
                cells.push(match position.modelled {
                    Some(modelled) => Line::from(vec![
                        Span::raw(format!("{} (", Cents::from_dollars(modelled.price))),
                        signed(modelled.from_current),
                        Span::raw(")"),
                    ]),
                    None => Line::default(),
                });
            }
            cells.extend([
                amount(position.value),
                amount(position.cost_basis),
                signed(position.gain_loss).into(),
            ]);
            if portfolio.modelled.is_some() {
                cells.extend(match position.modelled {
                    Some(modelled) => [
                        amount(modelled.valuation.value),
                        signed(modelled.valuation.gain_loss).into(),
                    ],
                    None => [
                        Line::styled(position.value.to_string(), FAINT),
                        Line::styled(position.gain_loss.signed(), FAINT),
                    ],
                });
            }
            if any_bar {
                cells.push(bar.unwrap_or_default());
            }
            GridRow::Cells {
                cells,
                shaded: false,
            }
        })
        .collect();

    Grid {
        columns,
        rows,
        has_totals: true,
    }
}

/// Without a 52-week range the scale would span only the paid, break-even
/// and current prices, so a move of a few cents could fill the whole bar.
fn price_bar(position: &Position) -> Option<Line<'static>> {
    let range = position.year_range?;
    let paid = || position.lots.iter().map(|lot| lot.price);
    let (lowest_paid, highest_paid) = (paid().min()?, paid().max()?);
    let current = position.current_price;
    let even = position.break_even;
    let modelled = position.modelled.map(|modelled| modelled.price);

    let prices = || {
        let fixed = [
            range.low,
            range.high,
            lowest_paid,
            highest_paid,
            even,
            current,
        ];
        fixed.into_iter().chain(modelled)
    };
    let (low, high) = (prices().min()?, prices().max()?);
    if low == high {
        return None;
    }
    let column = |price: Decimal| {
        let across = (price - low) / (high - low) * Decimal::from(BAR_WIDTH - 1);
        let nearest = across.round_dp_with_strategy(0, RoundingStrategy::MidpointAwayFromZero);
        usize::try_from(nearest).expect("a price within the bar")
    };

    let in_range = column(range.low)..=column(range.high);
    let paid_span = column(lowest_paid)..=column(highest_paid);
    let mut cells: Vec<(Color, char)> = (0..BAR_WIDTH)
        .map(
            |index| match (paid_span.contains(&index), in_range.contains(&index)) {
                (true, true) => (PAID, '━'),
                (true, false) => (PAID, '╍'),
                (false, true) => (FAINT, '─'),
                (false, false) => (FAINT, '╌'),
            },
        )
        .collect();

    let tone = if current >= even { GAIN } else { LOSS };
    let mut at_current = column(current);
    let mut at_even = column(even);
    // Sharing a column would hide break-even, so it moves a column toward its
    // side of the current price, or the current price moves when it can't.
    if at_current == at_even {
        if current < even {
            if at_even + 1 < BAR_WIDTH {
                at_even += 1;
            } else {
                at_current -= 1;
            }
        } else if at_even > 0 {
            at_even -= 1;
        } else {
            at_current += 1;
        }
    }
    for cell in &mut cells[at_current.min(at_even) + 1..at_current.max(at_even)] {
        cell.0 = tone;
    }
    if let Some(modelled) = modelled {
        cells[column(modelled)] = (MODELLED, '◆');
    }
    cells[at_even] = (PAID, '┃');
    cells[at_current] = (tone, '●');

    let spans = cells
        .into_iter()
        .map(|(colour, glyph)| Span::styled(glyph.to_string(), colour));
    Some(Line::from_iter(spans))
}

fn totals(position: &Position) -> Line<'static> {
    let amounts = format!(
        "{} shares  value {}  basis {}  ",
        money::with_commas(position.shares.into()),
        position.value,
        position.cost_basis,
    );
    Line::from(vec![Span::raw(amounts), signed(position.gain_loss)])
}

fn price_table(position: &Position) -> Grid {
    let mut points = position.price_points.clone();
    // The sort is stable, so points at the same price keep the order they
    // were listed in.
    points.sort_by_key(|point| Reverse(point.price));

    let rows = points
        .into_iter()
        .map(|point| {
            let current = point.label == Label::Current;
            let from_current = if current {
                Line::default()
            } else {
                signed(point.from_current).into()
            };
            let (value, gain_loss) = match point.valuation {
                Some(valuation) => (amount(valuation.value), signed(valuation.gain_loss).into()),
                None => (Line::default(), Line::default()),
            };
            GridRow::Cells {
                cells: vec![
                    text(point.label.to_string()),
                    price(point.price),
                    from_current,
                    value,
                    gain_loss,
                ],
                shaded: current,
            }
        })
        .collect();

    Grid {
        columns: vec![
            Column::left(""),
            Column::right("Price"),
            Column::right("From Current"),
            Column::right("Value"),
            Column::right("Gain/Loss"),
        ],
        rows,
        has_totals: false,
    }
}

fn lot_table(position: &Position) -> Grid {
    let shares = format!("{} shares", money::with_commas(position.shares.into()));
    let mut columns = vec![
        Column::left("Date").total("Total"),
        Column::left("Short/Long"),
        Column::right("Lot").total(shares),
        Column::right("Value").total(amount(position.value)),
        Column::right("Cost Basis").total(amount(position.cost_basis)),
        Column::right("Current/Share"),
        Column::right("Current G/L").total(signed(position.gain_loss)),
    ];
    if let Some(modelled) = position.modelled {
        columns.extend([
            Column::right("Modelled/Share"),
            Column::right("Modelled G/L").total(signed(modelled.valuation.gain_loss)),
        ]);
    }

    let first_short = position.lots.iter().position(|lot| lot.term == Term::Short);
    let mut rows = Vec::new();
    for (index, lot) in position.lots.iter().enumerate() {
        if index > 0 && first_short == Some(index) {
            rows.push(GridRow::Divider("⏶ Long-term / Short-term ⏷"));
        }
        let term = match lot.term {
            Term::Long => "Long-term",
            Term::Short => "Short-term",
        };
        let mut cells = vec![
            text(lot.date.to_string()),
            text(term),
            text(format!(
                "{} @ {}",
                lot.shares,
                Cents::from_dollars(lot.price)
            )),
            amount(lot.value),
            amount(lot.cost_basis),
            signed(lot.per_share).into(),
            signed(lot.gain_loss).into(),
        ];
        if let Some(modelled) = lot.modelled {
            cells.extend([
                signed(modelled.per_share).into(),
                signed(modelled.gain_loss).into(),
            ]);
        }
        rows.push(GridRow::Cells {
            cells,
            shaded: index % 2 == 1,
        });
    }

    Grid {
        columns,
        rows,
        has_totals: true,
    }
}

fn status(app: &App, showing: Option<String>) -> Line<'static> {
    match (&app.prompt, app.position()) {
        (Some(Prompt::Modelled(input)), Some(position)) => {
            let mut spans = vec![Span::raw(format!(
                "  {} modelled price: $",
                position.symbol
            ))];
            spans.extend(field(input));
            return Line::from(spans);
        }
        (Some(Prompt::Add(_)), _) => return Line::raw("  Enter answer  Esc cancel"),
        _ => {}
    }

    let sort = match app.sort {
        Sort::GainLoss => "gain/loss",
        Sort::Symbol => "A–Z",
    };
    let at = app.fetched_at;
    let mut parts = vec![
        Span::raw(format!(
            "↑↓ select  PgUp/PgDn scroll  s sort: {sort}  a add  m model  r refresh  q quit"
        )),
        Span::raw(format!(
            "prices as of {:02}:{:02}:{:02}",
            at.hour(),
            at.minute(),
            at.second()
        )),
    ];
    if app.request == Some(Request::Refresh) {
        parts.push(Span::raw("refreshing…"));
    }
    parts.extend(showing.map(Span::raw));
    parts.extend(app.notice.clone().map(Span::raw));
    if !app.errors.is_empty() {
        parts.push(Span::styled(app.errors.join("; "), LOSS));
    }

    let mut spans = vec![Span::raw("  ")];
    for (index, part) in parts.into_iter().enumerate() {
        if index > 0 {
            spans.push(Span::raw("  ·  "));
        }
        spans.push(part);
    }
    Line::from(spans)
}

fn render_adding(frame: &mut Frame, adding: &Adding, request: Option<&Request>, area: Rect) {
    let (answers, fallback, unit) = match &adding.step {
        Step::Date => (vec![], Some(adding.today.to_string()), ""),
        Step::Symbol { date } => (vec![date.to_string()], adding.suggested.clone(), ""),
        Step::Price { date, symbol } => (vec![date.to_string(), symbol.clone()], None, "$"),
        Step::Shares {
            date,
            symbol,
            price,
        } => (
            vec![date.to_string(), symbol.clone(), money::full_price(*price)],
            None,
            "",
        ),
    };

    let asking = answers.len();
    let mut answers = answers.into_iter();
    let mut lines: Vec<Line> = QUESTIONS
        .iter()
        .enumerate()
        .map(|(index, question)| {
            let label = format!("{question:<LABEL_WIDTH$}");
            if let Some(answer) = answers.next() {
                return Line::from(vec![Span::raw(label), Span::raw(answer)]);
            }
            if index != asking {
                return Line::styled(label, FAINT);
            }
            let mut spans = vec![Span::styled(label, HEADING), Span::raw(unit)];
            spans.extend(field(&adding.text));
            spans.extend(
                fallback
                    .clone()
                    .map(|fallback| Span::styled(format!(" ({fallback})"), FAINT)),
            );
            Line::from(spans)
        })
        .collect();

    let mut message = Vec::new();
    if let Some(error) = &adding.error {
        message.push(Span::styled(error.clone(), LOSS));
    }
    if let Some(Request::LookUp(symbol)) = request {
        if !message.is_empty() {
            message.push(Span::raw("  ·  "));
        }
        message.push(Span::raw(format!("looking up {symbol}…")));
    }
    lines.push(Line::default());
    lines.push(Line::from(message));

    let height = u16::try_from(lines.len()).unwrap_or(u16::MAX) + 2;
    let area = area.centered(Constraint::Length(ADDING_WIDTH), Constraint::Length(height));
    frame.render_widget(Clear, area);
    frame.render_widget(
        Paragraph::new(lines).block(pane(Line::raw(" Add a lot "))),
        area,
    );
}

fn field(typed: &str) -> [Span<'static>; 3] {
    let padding = FIELD_WIDTH.saturating_sub(typed.chars().count() + 1);
    [
        Span::raw(typed.to_string()).underlined(),
        Span::raw(" ").underlined().reversed(),
        Span::raw(" ".repeat(padding)).underlined(),
    ]
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use jiff::civil::{DateTime, date, datetime};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;
    use ratatui::crossterm::event::KeyCode::{self, Char, Enter, PageDown};
    use ratatui::style::{Color, Modifier};

    use super::*;
    use crate::app::Sort;
    use crate::portfolio::{self, YearRange};
    use crate::test_support::{asts, bksy, dec, quotes, security};

    const NOW: DateTime = datetime(2026, 11, 12, 10, 10, 12, 0);
    const LOTS_FILE: &str = "/somewhere/lots.json";
    const GREEN: Color = Color::Green;
    const RED: Color = Color::Red;
    const GRAY: Color = Color::Gray;
    const DARK_GRAY: Color = Color::DarkGray;
    const YELLOW: Color = Color::Rgb(245, 195, 68);
    const SHADED: Color = Color::Indexed(236);

    fn year_range(high: &str, low: &str) -> YearRange {
        YearRange {
            high: dec(high),
            low: dec(low),
        }
    }

    fn app_at(now: DateTime, year_ranges: HashMap<String, YearRange>) -> App {
        let mut app = App::new(
            vec![asts(), bksy()],
            quotes(&[("ASTS", "35.98"), ("BKSY", "23.53")]),
            year_ranges,
            now,
        );
        app.sort = Sort::Symbol;
        app.selected = 0;
        app
    }

    fn app() -> App {
        app_at(NOW, HashMap::new())
    }

    fn app_with_eight_lots() -> App {
        let lots: Vec<(&str, String, u32)> = (1..=8)
            .map(|n| ("2026-01-01", (10 + n).to_string(), n))
            .collect();
        let lots: Vec<(&str, &str, u32)> = lots
            .iter()
            .map(|(date, price, shares)| (*date, price.as_str(), *shares))
            .collect();
        App::new(
            vec![security("X", &lots)],
            quotes(&[("X", "15")]),
            HashMap::new(),
            NOW,
        )
    }

    fn press(app: &mut App, keys: &[KeyCode]) {
        for &key in keys {
            app.handle_key(key.into());
        }
    }

    fn draw(app: &mut App, width: u16, height: u16) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| render(frame, app, Path::new(LOTS_FILE)))
            .unwrap();
        terminal.backend().buffer().clone()
    }

    fn lines(buffer: &Buffer) -> Vec<String> {
        buffer
            .content
            .chunks(usize::from(buffer.area.width).max(1))
            .map(|row| row.iter().map(|cell| cell.symbol()).collect())
            .collect()
    }

    fn inside(line: &str) -> &str {
        let line = line.strip_prefix("│ ").unwrap_or(line);
        line.strip_suffix('│').unwrap_or(line).trim_end()
    }

    fn screen(app: &mut App, width: u16, height: u16) -> Vec<String> {
        lines(&draw(app, width, height))
            .iter()
            .map(|line| inside(line).to_string())
            .collect()
    }

    /// The column and row of the last place `text` appears on screen.
    fn find(buffer: &Buffer, text: &str) -> (u16, u16) {
        let (row, line) = lines(buffer)
            .into_iter()
            .enumerate()
            .rfind(|(_, line)| line.contains(text))
            .unwrap_or_else(|| panic!("{text:?} is not on screen"));
        let column = line[..line.rfind(text).unwrap()].chars().count();
        (column as u16, row as u16)
    }

    fn fg(buffer: &Buffer, text: &str) -> Color {
        buffer.cell(find(buffer, text)).unwrap().fg
    }

    fn bg(buffer: &Buffer, text: &str) -> Color {
        buffer.cell(find(buffer, text)).unwrap().bg
    }

    fn position(
        lots: &[(&str, u32)],
        current: &str,
        range: Option<YearRange>,
        modelled: Option<&str>,
    ) -> Position {
        let lots: Vec<_> = lots
            .iter()
            .map(|&(price, shares)| ("2026-01-01", price, shares))
            .collect();
        let symbol = || "X".to_string();
        portfolio::build(
            &[security("X", &lots)],
            &HashMap::from([(symbol(), dec(current))]),
            &range.map(|range| (symbol(), range)).into_iter().collect(),
            &modelled
                .map(|price| (symbol(), dec(price)))
                .into_iter()
                .collect(),
            date(2026, 11, 12),
        )
        .positions
        .remove(0)
    }

    fn bar(lots: &[(&str, u32)], current: &str, high: &str, low: &str) -> Line<'static> {
        price_bar(&position(lots, current, Some(year_range(high, low)), None)).unwrap()
    }

    fn colours(bar: &Line) -> Vec<(Color, String)> {
        bar.spans
            .iter()
            .map(|span| (span.style.fg.unwrap(), span.content.to_string()))
            .collect()
    }

    #[test]
    fn price_bar_places_each_price_on_a_20_column_scale() {
        assert_eq!(
            bar(&[("86.2", 10), ("30.49", 25)], "35.98", "120", "28").to_string(),
            "─━●━┃━━━━━━━━───────"
        );
        assert_eq!(
            bar(&[("26.8", 10)], "23.53", "40", "15").to_string(),
            "──────●──┃──────────"
        );
    }

    #[test]
    fn price_bar_colours_a_loss() {
        let cell = |colour, glyph: &str| (colour, glyph.to_string());
        let mut expected = vec![
            cell(DARK_GRAY, "─"),
            cell(GRAY, "━"),
            cell(RED, "●"),
            cell(RED, "━"),
            cell(GRAY, "┃"),
        ];
        expected.extend(vec![cell(GRAY, "━"); 8]);
        expected.extend(vec![cell(DARK_GRAY, "─"); 7]);
        assert_eq!(
            colours(&bar(&[("86.2", 10), ("30.49", 25)], "35.98", "120", "28")),
            expected
        );
    }

    #[test]
    fn price_bar_colours_a_gain() {
        let bar = bar(&[("40", 20), ("55", 10)], "82", "95", "35");
        assert_eq!(bar.to_string(), "──━┃━━━────────●────");
        let between: Vec<Color> = colours(&bar)[4..=14].iter().map(|cell| cell.0).collect();
        assert_eq!(between, [GREEN; 11]);
    }

    #[test]
    fn price_bar_moves_break_even_off_the_current_price() {
        assert_eq!(
            bar(&[("26.8", 10)], "26.5", "40", "15").to_string(),
            "─────────●┃─────────"
        );
        assert_eq!(
            bar(&[("26.8", 10)], "27.1", "40", "15").to_string(),
            "────────┃●──────────"
        );
    }

    #[test]
    fn price_bar_moves_the_current_price_when_break_even_is_at_the_end() {
        assert_eq!(
            bar(&[("100.2", 1)], "99.9", "100", "50").to_string(),
            format!("{}●┃", "─".repeat(18))
        );
        assert_eq!(
            bar(&[("49.8", 1)], "50.1", "100", "50").to_string(),
            format!("┃●{}", "─".repeat(18))
        );
    }

    #[test]
    fn price_bar_is_dashed_where_paid_prices_lie_outside_the_52_week_range() {
        assert_eq!(
            bar(&[("150", 10), ("40", 25)], "45", "90", "30").to_string(),
            "──●━━━━┃━━━╍╍╍╍╍╍╍╍╍"
        );
        assert_eq!(
            bar(&[("8", 30)], "52", "70", "30").to_string(),
            "┃╌╌╌╌╌╌──────●──────"
        );
    }

    #[test]
    fn price_bar_marks_a_modelled_price() {
        let range = Some(year_range("20", "10"));
        let bar = price_bar(&position(&[("12", 40)], "14", range, Some("30"))).unwrap();
        assert_eq!(bar.to_string(), "──┃─●──────╌╌╌╌╌╌╌╌◆");
        assert_eq!(colours(&bar).last(), Some(&(YELLOW, "◆".to_string())));
    }

    #[test]
    fn price_bar_needs_a_52_week_range() {
        assert_eq!(
            price_bar(&position(&[("26.8", 10)], "26.85", None, None)),
            None
        );
    }

    #[test]
    fn price_bar_needs_prices_that_differ() {
        let range = Some(year_range("10", "10"));
        assert_eq!(price_bar(&position(&[("10", 1)], "10", range, None)), None);
    }

    #[test]
    fn summary_lists_each_position_then_the_totals() {
        let screen = screen(&mut app(), 80, 24);
        assert!(screen[0].starts_with("┌ Summary ─"), "{}", screen[0]);
        assert_eq!(
            screen[1..5],
            [
                "  Symbol ▴  Shares  Current      Value  Cost Basis   Gain/Loss",
                "▶ ASTS          35   $35.98  $1,259.30   $1,624.25  ▼ -$364.95",
                "  BKSY          10   $23.53    $235.30     $268.00   ▼ -$32.70",
                "  Total                      $1,494.60   $1,892.25  ▼ -$397.65",
            ]
        );
        assert!(screen[5].starts_with("└─"), "{}", screen[5]);
    }

    #[test]
    fn summary_marks_the_selected_symbol() {
        let mut app = app();
        app.selected = 1;
        let screen = screen(&mut app, 80, 24);
        assert!(screen[2].starts_with("  ASTS"), "{}", screen[2]);
        assert!(screen[3].starts_with("▶ BKSY"), "{}", screen[3]);
    }

    #[test]
    fn summary_sorted_by_gain_loss_lists_the_highest_gain_first() {
        let mut app = app();
        app.sort = Sort::GainLoss;
        let screen = screen(&mut app, 80, 24);
        assert!(screen[1].starts_with("  Symbol  "), "{}", screen[1]);
        assert!(screen[1].ends_with("Gain/Loss ▾"), "{}", screen[1]);
        assert!(screen[2].starts_with("▶ BKSY"), "{}", screen[2]);
        assert!(screen[3].starts_with("  ASTS"), "{}", screen[3]);
    }

    #[test]
    fn summary_colours_gains_and_losses() {
        let mut app = App::new(
            vec![asts(), bksy()],
            quotes(&[("ASTS", "35.98"), ("BKSY", "30")]),
            HashMap::new(),
            NOW,
        );
        let buffer = draw(&mut app, 80, 24);
        assert_eq!(fg(&buffer, "▼ -$364.95"), RED);
        assert_eq!(fg(&buffer, "▲ +$32.00"), GREEN);
    }

    #[test]
    fn summary_adds_modelled_columns_counting_unmodelled_symbols_at_current() {
        let mut app = app();
        press(&mut app, &[Char('m'), Char('4'), Char('0'), Enter]);
        let screen = screen(&mut app, 120, 24);
        let cells = |line: &str| -> Vec<String> {
            line.split("  ")
                .map(str::trim)
                .filter(|cell| !cell.is_empty())
                .map(String::from)
                .collect()
        };
        assert_eq!(
            cells(&screen[1]),
            [
                "Symbol ▴",
                "Shares",
                "Current",
                "Modelled",
                "Value",
                "Cost Basis",
                "Gain/Loss",
                "Modelled Value",
                "Modelled G/L",
            ]
        );
        assert_eq!(
            cells(&screen[2]),
            [
                "▶ ASTS",
                "35",
                "$35.98",
                "$40.00 (▲ +$4.02)",
                "$1,259.30",
                "$1,624.25",
                "▼ -$364.95",
                "$1,400.00",
                "▼ -$224.25",
            ]
        );
        assert_eq!(
            cells(&screen[3]),
            [
                "BKSY",
                "10",
                "$23.53",
                "$235.30",
                "$268.00",
                "▼ -$32.70",
                "$235.30",
                "▼ -$32.70",
            ]
        );
        assert_eq!(
            cells(&screen[4]),
            [
                "Total",
                "$1,494.60",
                "$1,892.25",
                "▼ -$397.65",
                "$1,635.30",
                "▼ -$256.95",
            ]
        );
    }

    #[test]
    fn summary_has_no_modelled_columns_until_a_price_is_modelled() {
        let screen = screen(&mut app(), 120, 24);
        assert!(!screen[1].contains("Modelled"), "{}", screen[1]);
    }

    #[test]
    fn summary_dims_modelled_values_for_unmodelled_symbols() {
        let mut app = app();
        press(&mut app, &[Char('m'), Char('4'), Char('0'), Enter]);
        let buffer = draw(&mut app, 120, 24);
        assert_eq!(fg(&buffer, "$1,400.00"), Color::Reset);
        assert_eq!(fg(&buffer, "▼ -$224.25"), RED);
        // The last of each on screen is in the modelled columns.
        assert_eq!(fg(&buffer, "$235.30"), DARK_GRAY);
        assert_eq!(fg(&buffer, "▼ -$32.70"), DARK_GRAY);
    }

    #[test]
    fn summary_draws_a_price_bar_for_each_symbol_with_a_52_week_range() {
        let ranges = HashMap::from([("ASTS".to_string(), year_range("120", "28"))]);
        let screen = screen(&mut app_at(NOW, ranges), 100, 24);
        assert_eq!(
            screen[2],
            "▶ ASTS          35   $35.98  $1,259.30   $1,624.25  ▼ -$364.95  ─━●━┃━━━━━━━━───────"
        );
        assert_eq!(
            screen[3],
            "  BKSY          10   $23.53    $235.30     $268.00   ▼ -$32.70"
        );
    }

    #[test]
    fn a_table_too_wide_for_the_window_loses_whole_columns_from_the_right() {
        let ranges = HashMap::from([("ASTS".to_string(), year_range("120", "28"))]);
        let mut modelled = app_at(NOW, ranges);
        press(&mut modelled, &[Char('m'), Char('4'), Char('0'), Enter]);

        let wide_enough = screen(&mut modelled, 140, 24);
        assert!(
            wide_enough[2].ends_with("▼ -$224.25  ─━●━┃━━━━━━━━───────"),
            "{}",
            wide_enough[2]
        );

        let no_room_for_the_bar = screen(&mut modelled, 132, 24);
        assert!(
            no_room_for_the_bar[2].starts_with("▶ ASTS          35   $35.98  $40.00 (▲ +$4.02)"),
            "{}",
            no_room_for_the_bar[2]
        );
        assert!(
            no_room_for_the_bar[2].ends_with("$1,400.00    ▼ -$224.25"),
            "{}",
            no_room_for_the_bar[2]
        );

        let narrow = screen(&mut app(), 60, 24);
        assert_eq!(
            narrow[1..5],
            [
                "  Symbol ▴  Shares  Current      Value  Cost Basis",
                "▶ ASTS          35   $35.98  $1,259.30   $1,624.25",
                "  BKSY          10   $23.53    $235.30     $268.00",
                "  Total                      $1,494.60   $1,892.25",
            ]
        );
    }

    #[test]
    fn a_window_narrower_than_the_first_column_still_shows_it() {
        let screen = screen(&mut app(), 12, 24);
        assert_eq!(screen[2], "▶ ASTS");
        assert_eq!(screen[4], "  Total");
    }

    #[test]
    fn selected_symbol_has_a_pane_titled_with_it_that_starts_with_its_totals() {
        let buffer = draw(&mut app(), 100, 30);
        let screen = lines(&buffer);
        assert!(screen[6].starts_with("┌ ASTS ─"), "{}", screen[6]);
        assert_eq!(fg(&buffer, "ASTS ─"), Color::Cyan);
        assert_eq!(
            inside(&screen[7]),
            "35 shares  value $1,259.30  basis $1,624.25  ▼ -$364.95"
        );
        assert_eq!(inside(&screen[8]), "");
    }

    #[test]
    fn price_table_lists_price_points_from_the_highest_down() {
        let screen = screen(&mut app(), 100, 30);
        assert_eq!(
            screen[9..14],
            [
                "               Price  From Current      Value     Gain/Loss",
                "Highest paid  $86.20     ▲ +$50.22  $3,017.00  ▲ +$1,392.75",
                "Break-even    $46.41     ▲ +$10.43",
                "Current       $35.98                $1,259.30    ▼ -$364.95",
                "Lowest paid   $30.49      ▼ -$5.49  $1,067.15    ▼ -$557.10",
            ]
        );
        assert_eq!(screen[14], "");
    }

    #[test]
    fn price_table_shades_the_current_price() {
        let buffer = draw(&mut app(), 100, 30);
        assert_eq!(bg(&buffer, "Current   "), SHADED);
        assert_eq!(bg(&buffer, "Break-even"), Color::Reset);
        assert_eq!(bg(&buffer, "Lowest paid"), Color::Reset);
    }

    #[test]
    fn price_table_includes_the_52_week_range_and_a_modelled_price() {
        let ranges = HashMap::from([("ASTS".to_string(), year_range("133.86", "27.58"))]);
        let mut app = app_at(NOW, ranges);
        press(&mut app, &[Char('m'), Char('4'), Char('0'), Enter]);
        let screen = screen(&mut app, 120, 34);
        let labels: Vec<&str> = screen[10..17]
            .iter()
            .map(|line| line.split("  ").next().unwrap())
            .collect();
        assert_eq!(
            labels,
            [
                "52-week high",
                "Highest paid",
                "Break-even",
                "Modelled",
                "Current",
                "Lowest paid",
                "52-week low",
            ]
        );
    }

    #[test]
    fn zero_is_neither_a_gain_nor_a_loss() {
        let mut app = App::new(
            vec![asts(), bksy()],
            quotes(&[("ASTS", "30.49"), ("BKSY", "23.53")]),
            HashMap::new(),
            NOW,
        );
        app.sort = Sort::Symbol;
        let screen = screen(&mut app, 100, 30);
        assert_eq!(
            screen[13],
            "Lowest paid   $30.49       = $0.00  $1,067.15    ▼ -$557.10"
        );
        assert_eq!(
            screen[17],
            "2026-11-05  Short-term  25 @ $30.49    $762.25     $762.25        = $0.00      = $0.00"
        );
        assert_eq!(fg(&draw(&mut app, 100, 30), "= $0.00"), Color::Reset);
    }

    #[test]
    fn lot_table_divides_long_term_lots_from_short_term() {
        let next_summer = datetime(2027, 8, 1, 9, 0, 0, 0);
        let screen = screen(&mut app_at(next_summer, HashMap::new()), 100, 30);
        assert_eq!(
            screen[15..20],
            [
                "Date        Short/Long          Lot      Value  Cost Basis  Current/Share  Current G/L",
                "2026-07-01  Long-term   10 @ $86.20    $359.80     $862.00      ▼ -$50.22   ▼ -$502.20",
                "----------------------------- ⏶ Long-term / Short-term ⏷ -----------------------------",
                "2026-11-05  Short-term  25 @ $30.49    $899.50     $762.25       ▲ +$5.49   ▲ +$137.25",
                "Total                     35 shares  $1,259.30   $1,624.25                  ▼ -$364.95",
            ]
        );
    }

    #[test]
    fn lot_table_has_no_divider_when_every_lot_is_on_one_side() {
        for now in [NOW, datetime(2027, 12, 1, 9, 0, 0, 0)] {
            let screen = screen(&mut app_at(now, HashMap::new()), 100, 30);
            assert!(
                !screen.iter().any(|line| line.contains("---")),
                "at {now}: {screen:#?}"
            );
        }
    }

    #[test]
    fn lot_table_adds_modelled_columns_for_a_modelled_price() {
        let mut app = app();
        press(&mut app, &[Char('m'), Char('4'), Char('0'), Enter]);
        let screen = screen(&mut app, 130, 30);
        assert!(
            screen[16].ends_with("Current G/L  Modelled/Share  Modelled G/L"),
            "{}",
            screen[16]
        );
        assert!(
            screen[17].ends_with("▼ -$502.20       ▼ -$46.20    ▼ -$462.00"),
            "{}",
            screen[17]
        );
        assert!(
            screen[19].ends_with("▼ -$364.95                    ▼ -$224.25"),
            "{}",
            screen[19]
        );
    }

    #[test]
    fn lot_table_shades_every_other_lot_through_the_divider() {
        let next_summer = datetime(2027, 8, 1, 9, 0, 0, 0);
        let buffer = draw(&mut app_at(next_summer, HashMap::new()), 100, 30);
        assert_eq!(bg(&buffer, "2026-07-01"), Color::Reset);
        assert_eq!(bg(&buffer, "⏶ Long-term"), Color::Reset);
        assert_eq!(fg(&buffer, "⏶ Long-term"), YELLOW);
        assert_eq!(bg(&buffer, "2026-11-05"), SHADED);
    }

    #[test]
    fn table_headers_and_totals_are_bold() {
        let buffer = draw(&mut app(), 100, 30);
        let bold = |text: &str| {
            let cell = buffer.cell(find(&buffer, text)).unwrap();
            cell.modifier.contains(Modifier::BOLD)
        };
        assert!(bold("Short/Long"));
        assert!(bold("35 shares  $"));
        assert!(!bold("Short-term"));
    }

    #[test]
    fn lot_table_scrolls_under_its_header_and_totals() {
        let mut app = app_with_eight_lots();
        let lots_shown = |screen: &[String]| -> Vec<String> {
            screen
                .iter()
                .filter(|line| line.starts_with("2026-01-01"))
                .map(|line| line.split("  ").nth(2).unwrap().trim().to_string())
                .collect()
        };

        let screen = screen(&mut app, 130, 21);
        assert_eq!(
            lots_shown(&screen),
            ["1 @ $11.00", "2 @ $12.00", "3 @ $13.00"]
        );
        assert!(screen[14].starts_with("Date "), "{}", screen[14]);
        assert!(screen[18].starts_with("Total "), "{}", screen[18]);
        assert!(screen[20].contains("rows 1–3 of 8"), "{}", screen[20]);

        press(&mut app, &[PageDown]);
        let screen = self::screen(&mut app, 130, 21);
        assert_eq!(
            lots_shown(&screen),
            ["3 @ $13.00", "4 @ $14.00", "5 @ $15.00"]
        );
        assert!(screen[14].starts_with("Date "), "{}", screen[14]);
        assert!(screen[18].starts_with("Total "), "{}", screen[18]);
        assert!(screen[20].contains("rows 3–5 of 8"), "{}", screen[20]);
    }

    #[test]
    fn scrolling_past_the_end_shows_the_last_page() {
        let mut app = app_with_eight_lots();
        screen(&mut app, 130, 21);
        press(&mut app, &[PageDown, PageDown, PageDown, PageDown]);
        let screen = screen(&mut app, 130, 21);
        assert!(screen[17].contains("8 @ $18.00"), "{}", screen[17]);
        assert!(screen[20].contains("rows 6–8 of 8"), "{}", screen[20]);
        assert_eq!(app.lot_scroll, 5);
    }

    #[test]
    fn status_line_says_when_there_is_no_room_for_any_lot() {
        let screen = screen(&mut app_with_eight_lots(), 130, 18);
        assert!(screen[14].starts_with("Date "), "{}", screen[14]);
        assert!(screen[15].starts_with("Total "), "{}", screen[15]);
        assert!(screen[17].ends_with("rows 0 of 8"), "{}", screen[17]);
    }

    #[test]
    fn lot_table_that_fits_is_not_scrolled() {
        let mut app = app_with_eight_lots();
        app.lot_scroll = 3;
        let screen = screen(&mut app, 100, 40);
        assert!(screen[15].contains("1 @ $11.00"), "{}", screen[15]);
        assert!(screen[23].starts_with("Total "), "{}", screen[23]);
        assert!(!screen[39].contains("rows"), "{}", screen[39]);
        assert_eq!(app.lot_scroll, 0);
    }

    #[test]
    fn status_line_shows_the_keys_the_sort_and_the_fetch_time() {
        let screen = screen(&mut app(), 120, 30);
        assert_eq!(
            screen[29],
            "  ↑↓ select  PgUp/PgDn scroll  s sort: A–Z  a add  m model  r refresh  q quit  ·  prices as of 10:10:12"
        );

        let mut by_gain_loss = app();
        by_gain_loss.sort = Sort::GainLoss;
        let screen = self::screen(&mut by_gain_loss, 120, 30);
        assert!(screen[29].contains("s sort: gain/loss"), "{}", screen[29]);
    }

    #[test]
    fn status_line_shows_errors_in_red() {
        let mut app = app();
        app.errors = vec![
            "no price for ASTS from Finnhub".to_string(),
            "couldn't fetch BKSY: timeout".to_string(),
        ];
        let buffer = draw(&mut app, 180, 30);
        let status = lines(&buffer).pop().unwrap();
        let errors = "no price for ASTS from Finnhub; couldn't fetch BKSY: timeout";
        assert!(status.trim_end().ends_with(errors), "{status}");
        assert_eq!(fg(&buffer, "no price for ASTS"), RED);
    }

    #[test]
    fn status_line_says_when_a_refresh_is_running() {
        let mut app = app();
        press(&mut app, &[Char('r')]);
        let screen = screen(&mut app, 120, 30);
        assert!(
            screen[29].ends_with("prices as of 10:10:12  ·  refreshing…"),
            "{}",
            screen[29]
        );
    }

    fn type_in(app: &mut App, text: &str) {
        for character in text.chars() {
            app.handle_key(Char(character).into());
        }
    }

    fn status_line(app: &mut App) -> String {
        screen(app, 130, 30).pop().unwrap()
    }

    fn adding_box(buffer: &Buffer) -> Rect {
        let (x, y) = find(buffer, "┌ Add a lot ");
        let lines = lines(buffer);
        let top = &lines[usize::from(y)];
        let width = top
            .chars()
            .skip(usize::from(x))
            .position(|character| character == '┐')
            .unwrap()
            + 1;
        let height = lines[usize::from(y)..]
            .iter()
            .position(|line| line.chars().nth(usize::from(x)) == Some('└'))
            .unwrap()
            + 1;
        Rect::new(x, y, width as u16, height as u16)
    }

    fn adding_lines(app: &mut App) -> Vec<String> {
        let buffer = draw(app, 130, 30);
        let area = adding_box(&buffer);
        lines(&buffer)[usize::from(area.top() + 1)..usize::from(area.bottom() - 1)]
            .iter()
            .map(|line| {
                let line: String = line
                    .chars()
                    .skip(usize::from(area.x))
                    .take(usize::from(area.width))
                    .collect();
                inside(&line).to_string()
            })
            .collect()
    }

    #[test]
    fn adding_a_lot_asks_one_thing_at_a_time_in_a_box_with_the_answers_so_far() {
        let mut app = app();
        press(&mut app, &[Char('a')]);
        assert_eq!(
            adding_lines(&mut app),
            [
                "Date               (2026-11-12)",
                "Symbol",
                "Price",
                "Shares",
                "",
                ""
            ]
        );
        press(&mut app, &[Enter]);
        assert_eq!(
            adding_lines(&mut app),
            [
                "Date    2026-11-12",
                "Symbol             (ASTS)",
                "Price",
                "Shares",
                "",
                ""
            ]
        );
        press(&mut app, &[Enter]);
        assert_eq!(
            adding_lines(&mut app),
            [
                "Date    2026-11-12",
                "Symbol  ASTS",
                "Price   $",
                "Shares",
                "",
                ""
            ]
        );
        type_in(&mut app, "10.835");
        press(&mut app, &[Enter]);
        assert_eq!(
            adding_lines(&mut app),
            [
                "Date    2026-11-12",
                "Symbol  ASTS",
                "Price   $10.835",
                "Shares",
                "",
                ""
            ]
        );
    }

    #[test]
    fn the_box_for_adding_a_lot_sits_in_the_middle_of_the_panes() {
        let mut app = app();
        press(&mut app, &[Char('a')]);
        let buffer = draw(&mut app, 130, 30);
        let area = adding_box(&buffer);
        assert_eq!(area.left(), 130 - area.right());
        let (above, below) = (area.top(), 29 - area.bottom());
        assert!(above.abs_diff(below) <= 1, "{area:?}");
        assert!(lines(&buffer)[0].starts_with("┌ Summary ─"));
    }

    #[test]
    fn the_question_is_picked_out_and_the_questions_after_it_are_dimmed() {
        let mut app = app();
        press(&mut app, &[Char('a'), Enter]);
        let buffer = draw(&mut app, 130, 30);
        let area = adding_box(&buffer);
        let label = |row: u16| buffer.cell((area.x + 2, area.y + row)).unwrap();
        assert_eq!(label(1).fg, Color::Reset, "Date has been answered");
        assert_eq!(label(2).fg, Color::Cyan, "Symbol is being asked");
        assert!(label(2).modifier.contains(Modifier::BOLD));
        assert_eq!(label(3).fg, DARK_GRAY, "Price is still to come");
        assert_eq!(label(4).fg, DARK_GRAY, "Shares is still to come");
        assert_eq!(fg(&buffer, "(ASTS)"), DARK_GRAY);
    }

    #[test]
    fn an_answer_is_typed_into_an_underlined_field_with_any_complaint_below() {
        let mut app = app();
        press(&mut app, &[Char('a')]);
        type_in(&mut app, "tomorrow");
        press(&mut app, &[Enter]);
        let lines = adding_lines(&mut app);
        assert_eq!(lines[0], "Date    tomorrow   (2026-11-12)");
        assert_eq!(lines[5], "not a date: tomorrow");
        let buffer = draw(&mut app, 130, 30);
        assert_eq!(fg(&buffer, "not a date"), RED);

        // The field is ten columns wide: what's typed, the cursor, then padding.
        let (start, row) = find(&buffer, "tomorrow   (");
        let modifiers: Vec<Modifier> = (start..start + 11)
            .map(|x| buffer.cell((x, row)).unwrap().modifier)
            .collect();
        let typed = Modifier::UNDERLINED;
        let cursor = Modifier::UNDERLINED | Modifier::REVERSED;
        let mut expected = vec![typed; 8];
        expected.extend([cursor, typed, Modifier::empty()]);
        assert_eq!(modifiers, expected);
    }

    #[test]
    fn looking_up_a_symbol_says_so_below_the_questions() {
        let mut app = app();
        press(&mut app, &[Char('a'), Enter]);
        type_in(&mut app, "rklb");
        press(&mut app, &[Enter]);
        let lines = adding_lines(&mut app);
        assert_eq!(lines[1], "Symbol  RKLB       (ASTS)");
        assert_eq!(lines[5], "looking up RKLB…");
    }

    #[test]
    fn status_line_shows_the_keys_for_adding_a_lot() {
        let mut app = app();
        press(&mut app, &[Char('a')]);
        assert_eq!(status_line(&mut app), "  Enter answer  Esc cancel");
    }

    #[test]
    fn status_line_says_when_a_lot_has_been_added() {
        let mut app = app();
        let lot = crate::lots::Lot {
            date: date(2026, 9, 1),
            price: dec("40"),
            shares: 5,
        };
        app.saved("ASTS", lot, Ok(()));
        let buffer = draw(&mut app, 150, 30);
        let status = lines(&buffer).pop().unwrap();
        let notice = "prices as of 10:10:12  ·  added 5 ASTS @ $40.00 on 2026-09-01";
        assert!(status.trim_end().ends_with(notice), "{status}");
        assert_eq!(fg(&buffer, "added 5 ASTS"), Color::Reset);
    }

    #[test]
    fn status_line_becomes_the_modelled_price_input() {
        let mut app = app();
        press(&mut app, &[Char('m'), Char('4')]);
        let buffer = draw(&mut app, 60, 30);
        let status = lines(&buffer).pop().unwrap();
        assert_eq!(status.trim_end(), "  ASTS modelled price: $4");

        // The prompt takes 24 columns. The field after it is ten wide: what's
        // typed, the cursor, then padding.
        let underlined: Vec<bool> = (22..36)
            .map(|x| {
                let cell = buffer.cell((x, 29)).unwrap();
                cell.modifier.contains(Modifier::UNDERLINED)
            })
            .collect();
        let mut expected = vec![false; 2];
        expected.extend([true; 10]);
        expected.extend([false; 2]);
        assert_eq!(underlined, expected);
        let cursor = buffer.cell((25, 29)).unwrap();
        assert!(cursor.modifier.contains(Modifier::REVERSED));
    }

    #[test]
    fn modelled_price_field_grows_past_its_width() {
        let mut app = app();
        press(&mut app, &[Char('m')]);
        for character in "1234567890.5".chars() {
            press(&mut app, &[Char(character)]);
        }
        let buffer = draw(&mut app, 60, 30);
        let status = lines(&buffer).pop().unwrap();
        assert_eq!(status.trim_end(), "  ASTS modelled price: $1234567890.5");
        let after_text = buffer.cell((36, 29)).unwrap();
        assert!(after_text.modifier.contains(Modifier::REVERSED));
        let beyond = buffer.cell((37, 29)).unwrap();
        assert!(!beyond.modifier.contains(Modifier::UNDERLINED));
    }

    #[test]
    fn with_no_lots_it_says_how_to_add_one_and_where_it_goes() {
        let mut empty = App::new(vec![], HashMap::new(), HashMap::new(), NOW);
        let screen = screen(&mut empty, 110, 12);
        assert!(screen[0].starts_with("┌ Summary ─"), "{}", screen[0]);
        assert_eq!(screen[1], "No lots yet. Press a to add one to");
        assert_eq!(screen[2], LOTS_FILE);
        assert!(screen[3].starts_with("└─"), "{}", screen[3]);
        assert_eq!(screen[4], "");
        assert!(screen[11].starts_with("  ↑↓ select"), "{}", screen[11]);
    }

    #[test]
    fn draws_in_a_window_too_small_for_everything() {
        for (width, height) in [(30, 10), (80, 4), (10, 2), (1, 1), (0, 0)] {
            let mut app = app();
            let screen = screen(&mut app, width, height);
            assert_eq!(screen.len(), height as usize);
            press(&mut app, &[Char('a')]);
            let screen = self::screen(&mut app, width, height);
            assert_eq!(screen.len(), height as usize);
        }
        let screen = screen(&mut app(), 80, 4);
        assert!(screen[3].contains("↑↓ select"), "{}", screen[3]);
    }
}
