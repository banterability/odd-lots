use std::collections::HashMap;
use std::fmt;

use jiff::ToSpan;
use jiff::civil::Date;
use rust_decimal::Decimal;

use crate::lots;
use crate::money::Cents;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Portfolio {
    pub positions: Vec<Position>,
    pub cost_basis: Cents,
    pub value: Cents,
    pub gain_loss: Cents,
    pub modelled: Option<Valuation>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Position {
    pub symbol: String,
    pub current_price: Decimal,
    pub shares: u32,
    pub cost_basis: Cents,
    pub value: Cents,
    pub gain_loss: Cents,
    pub break_even: Decimal,
    pub year_range: Option<YearRange>,
    pub modelled: Option<ModelledPosition>,
    pub lots: Vec<ValuedLot>,
    pub price_points: Vec<PricePoint>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValuedLot {
    pub date: Date,
    pub price: Decimal,
    pub shares: u32,
    pub cost_basis: Cents,
    pub value: Cents,
    pub per_share: Cents,
    pub gain_loss: Cents,
    pub term: Term,
    pub modelled: Option<ModelledLot>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Term {
    Long,
    Short,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct YearRange {
    pub high: Decimal,
    pub low: Decimal,
}

impl YearRange {
    /// Finnhub's 52-week figures stop at the previous close, so they're
    /// widened with the range of each fresh quote.
    pub fn including(self, day_high: Decimal, day_low: Decimal) -> Self {
        Self {
            high: self.high.max(day_high),
            low: self.low.min(day_low),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Valuation {
    pub value: Cents,
    pub gain_loss: Cents,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelledPosition {
    pub price: Decimal,
    pub from_current: Cents,
    pub valuation: Valuation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelledLot {
    pub per_share: Cents,
    pub gain_loss: Cents,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PricePoint {
    pub label: Label,
    pub price: Decimal,
    pub from_current: Cents,
    pub valuation: Option<Valuation>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Label {
    YearHigh,
    HighestPaid,
    BreakEven,
    Current,
    Modelled,
    LowestPaid,
    YearLow,
}

impl fmt::Display for Label {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Label::YearHigh => "52-week high",
            Label::HighestPaid => "Highest paid",
            Label::BreakEven => "Break-even",
            Label::Current => "Current",
            Label::Modelled => "Modelled",
            Label::LowestPaid => "Lowest paid",
            Label::YearLow => "52-week low",
        })
    }
}

pub fn build(
    lots: &[lots::Security],
    current_prices: &HashMap<String, Decimal>,
    year_ranges: &HashMap<String, YearRange>,
    modelled_prices: &HashMap<String, Decimal>,
    today: Date,
) -> Portfolio {
    let positions: Vec<Position> = lots
        .iter()
        .map(|security| {
            let symbol = security.symbol.as_str();
            let current_price = current_prices
                .get(symbol)
                .expect("a current price for every symbol");
            position(
                security,
                *current_price,
                year_ranges.get(symbol).copied(),
                modelled_prices.get(symbol).copied(),
                today,
            )
        })
        .collect();

    let cost_basis: Cents = positions.iter().map(|p| p.cost_basis).sum();
    let value: Cents = positions.iter().map(|p| p.value).sum();
    // Positions without a modelled price count at their current value, so the
    // total compares with the portfolio's.
    let modelled = positions.iter().any(|p| p.modelled.is_some()).then(|| {
        let value: Cents = positions
            .iter()
            .map(|p| p.modelled.map_or(p.value, |m| m.valuation.value))
            .sum();
        Valuation {
            value,
            gain_loss: value - cost_basis,
        }
    });

    Portfolio {
        positions,
        cost_basis,
        value,
        gain_loss: value - cost_basis,
        modelled,
    }
}

fn position(
    security: &lots::Security,
    current_price: Decimal,
    year_range: Option<YearRange>,
    modelled_price: Option<Decimal>,
    today: Date,
) -> Position {
    let lots: Vec<ValuedLot> = security
        .transactions
        .iter()
        .map(|lot| valued_lot(lot, current_price, modelled_price, today))
        .collect();
    let cost_basis: Cents = lots.iter().map(|lot| lot.cost_basis).sum();
    let value: Cents = lots.iter().map(|lot| lot.value).sum();
    let shares: u32 = lots.iter().map(|lot| lot.shares).sum();
    let paid = || lots.iter().map(|lot| lot.price);
    let highest_paid = paid().max().expect("a security has at least one lot");
    let lowest_paid = paid().min().expect("a security has at least one lot");
    let break_even = cost_basis.break_even(shares);

    let from_current = |price: Decimal| Cents::from_dollars(price - current_price);
    let valued_at = |price: Decimal| {
        let value = Cents::for_shares(shares, price);
        Valuation {
            value,
            gain_loss: value - cost_basis,
        }
    };
    let point = |label: Label, price: Decimal| PricePoint {
        label,
        price,
        from_current: from_current(price),
        valuation: Some(valued_at(price)),
    };
    let price_points = [
        year_range.map(|range| point(Label::YearHigh, range.high)),
        Some(point(Label::HighestPaid, highest_paid)),
        Some(PricePoint {
            label: Label::BreakEven,
            price: break_even,
            from_current: from_current(break_even),
            valuation: None,
        }),
        Some(point(Label::Current, current_price)),
        modelled_price.map(|price| point(Label::Modelled, price)),
        Some(point(Label::LowestPaid, lowest_paid)),
        year_range.map(|range| point(Label::YearLow, range.low)),
    ]
    .into_iter()
    .flatten()
    .collect();

    Position {
        symbol: security.symbol.clone(),
        current_price,
        shares,
        cost_basis,
        value,
        gain_loss: value - cost_basis,
        break_even,
        year_range,
        modelled: modelled_price.map(|price| ModelledPosition {
            price,
            from_current: from_current(price),
            valuation: valued_at(price),
        }),
        lots,
        price_points,
    }
}

fn valued_lot(
    lot: &lots::Lot,
    current_price: Decimal,
    modelled_price: Option<Decimal>,
    today: Date,
) -> ValuedLot {
    let cost_basis = Cents::for_shares(lot.shares, lot.price);
    let value = Cents::for_shares(lot.shares, current_price);
    ValuedLot {
        date: lot.date,
        price: lot.price,
        shares: lot.shares,
        cost_basis,
        value,
        per_share: Cents::from_dollars(current_price - lot.price),
        gain_loss: value - cost_basis,
        term: term(lot.date, today),
        modelled: modelled_price.map(|price| ModelledLot {
            per_share: Cents::from_dollars(price - lot.price),
            gain_loss: Cents::for_shares(lot.shares, price) - cost_basis,
        }),
    }
}

/// A lot turns long-term the day after its first anniversary. One bought on
/// 29 February has its anniversary on 28 February.
fn term(bought: Date, today: Date) -> Term {
    let anniversary = bought.checked_add(1.year());
    if anniversary.is_ok_and(|anniversary| today > anniversary) {
        Term::Long
    } else {
        Term::Short
    }
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;

    use super::*;
    use crate::test_support::{dec, usd};

    fn security(symbol: &str, transactions: &[(&str, &str, u32)]) -> lots::Security {
        lots::Security {
            symbol: symbol.to_string(),
            transactions: transactions
                .iter()
                .map(|&(date, price, shares)| lots::Lot {
                    date: date.parse().unwrap(),
                    price: dec(price),
                    shares,
                })
                .collect(),
        }
    }

    fn asts() -> lots::Security {
        security(
            "ASTS",
            &[("2026-07-01", "86.2", 10), ("2026-11-05", "30.49", 25)],
        )
    }

    fn bksy() -> lots::Security {
        security("BKSY", &[("2026-08-20", "26.8", 10)])
    }

    fn prices(by_symbol: &[(&str, &str)]) -> HashMap<String, Decimal> {
        by_symbol
            .iter()
            .map(|&(symbol, price)| (symbol.to_string(), dec(price)))
            .collect()
    }

    fn asts_year_range() -> HashMap<String, YearRange> {
        let range = YearRange {
            high: dec("133.86"),
            low: dec("27.58"),
        };
        HashMap::from([("ASTS".to_string(), range)])
    }

    struct Scenario {
        lots: Vec<lots::Security>,
        prices: HashMap<String, Decimal>,
        year_ranges: HashMap<String, YearRange>,
        modelled: HashMap<String, Decimal>,
        today: Date,
    }

    impl Default for Scenario {
        fn default() -> Self {
            Self {
                lots: vec![asts()],
                prices: prices(&[("ASTS", "35.98")]),
                year_ranges: HashMap::new(),
                modelled: HashMap::new(),
                today: date(2026, 11, 12),
            }
        }
    }

    impl Scenario {
        fn of(transactions: &[(&str, &str, u32)]) -> Self {
            Self {
                lots: vec![security("ASTS", transactions)],
                ..Self::default()
            }
        }

        fn with_bksy() -> Self {
            Self {
                lots: vec![asts(), bksy()],
                prices: prices(&[("ASTS", "35.98"), ("BKSY", "23.53")]),
                ..Self::default()
            }
        }

        fn build(&self) -> Portfolio {
            build(
                &self.lots,
                &self.prices,
                &self.year_ranges,
                &self.modelled,
                self.today,
            )
        }

        fn position(&self) -> Position {
            self.build().positions.remove(0)
        }
    }

    fn labels(position: &Position) -> Vec<Label> {
        position.price_points.iter().map(|p| p.label).collect()
    }

    fn point(position: &Position, label: Label) -> PricePoint {
        *position
            .price_points
            .iter()
            .find(|p| p.label == label)
            .unwrap()
    }

    #[test]
    fn each_lot_is_valued_at_the_current_price() {
        let position = Scenario::default().position();
        let amounts: Vec<_> = position
            .lots
            .iter()
            .map(|lot| (lot.cost_basis, lot.value, lot.per_share, lot.gain_loss))
            .collect();
        assert_eq!(
            amounts,
            [
                (usd("862"), usd("359.8"), usd("-50.22"), usd("-502.2")),
                (usd("762.25"), usd("899.5"), usd("5.49"), usd("137.25")),
            ]
        );
    }

    #[test]
    fn position_totals_sum_its_lots() {
        let position = Scenario::default().position();
        assert_eq!(position.shares, 35);
        assert_eq!(position.cost_basis, usd("1624.25"));
        assert_eq!(position.value, usd("1259.3"));
        assert_eq!(position.gain_loss, usd("-364.95"));
    }

    #[test]
    fn portfolio_totals_sum_its_positions() {
        let portfolio = Scenario::with_bksy().build();
        assert_eq!(portfolio.cost_basis, usd("1892.25"));
        assert_eq!(portfolio.value, usd("1494.6"));
        assert_eq!(portfolio.gain_loss, usd("-397.65"));
    }

    #[test]
    fn portfolio_modelled_totals_count_unmodelled_positions_at_the_current_price() {
        let scenario = Scenario {
            modelled: prices(&[("ASTS", "40")]),
            ..Scenario::with_bksy()
        };
        assert_eq!(
            scenario.build().modelled,
            Some(Valuation {
                value: usd("1635.3"),
                gain_loss: usd("-256.95"),
            })
        );
    }

    #[test]
    fn portfolio_has_no_modelled_totals_without_a_modelled_price() {
        assert_eq!(Scenario::default().build().modelled, None);
    }

    #[test]
    fn position_has_its_break_even() {
        assert_eq!(Scenario::default().position().break_even, dec("46.41"));
    }

    #[test]
    fn break_even_is_worked_out_from_the_rounded_cost_basis() {
        let position = Scenario::of(&[("2026-07-01", "3.3333333333333335", 3)]).position();
        assert_eq!(point(&position, Label::BreakEven).price, dec("3.34"));
    }

    #[test]
    fn position_has_its_year_range() {
        let scenario = Scenario {
            year_ranges: asts_year_range(),
            ..Scenario::default()
        };
        assert_eq!(
            scenario.position().year_range,
            Some(YearRange {
                high: dec("133.86"),
                low: dec("27.58"),
            })
        );
    }

    #[test]
    fn position_without_a_year_range() {
        assert_eq!(Scenario::default().position().year_range, None);
    }

    fn year_range_to_yesterday() -> YearRange {
        YearRange {
            high: dec("133.8599"),
            low: dec("34.87"),
        }
    }

    #[test]
    fn year_range_including_a_day_takes_its_low() {
        let widened = year_range_to_yesterday().including(dec("35.07"), dec("28.98"));
        assert_eq!(widened.low, dec("28.98"));
    }

    #[test]
    fn year_range_including_a_day_takes_its_high() {
        let widened = year_range_to_yesterday().including(dec("140.5"), dec("130"));
        assert_eq!(widened.high, dec("140.5"));
    }

    #[test]
    fn year_range_including_a_day_inside_it_is_unchanged() {
        let widened = year_range_to_yesterday().including(dec("41"), dec("39"));
        assert_eq!(widened, year_range_to_yesterday());
    }

    #[test]
    fn lot_held_exactly_a_year_is_short_term() {
        let position = Scenario::of(&[("2025-11-12", "30", 1)]).position();
        assert_eq!(position.lots[0].term, Term::Short);
    }

    #[test]
    fn lot_held_a_year_and_a_day_is_long_term() {
        let position = Scenario::of(&[("2025-11-11", "30", 1)]).position();
        assert_eq!(position.lots[0].term, Term::Long);
    }

    #[test]
    fn lot_bought_on_a_leap_day_turns_long_term_on_the_first_of_march() {
        let term_on = |today| {
            let scenario = Scenario {
                today,
                ..Scenario::of(&[("2024-02-29", "30", 1)])
            };
            scenario.position().lots[0].term
        };
        assert_eq!(term_on(date(2025, 2, 28)), Term::Short);
        assert_eq!(term_on(date(2025, 3, 1)), Term::Long);
    }

    #[test]
    fn price_points_without_a_year_range_or_modelled_price() {
        let position = Scenario::default().position();
        assert_eq!(
            labels(&position),
            [
                Label::HighestPaid,
                Label::BreakEven,
                Label::Current,
                Label::LowestPaid,
            ]
        );
        assert_eq!(position.modelled, None);
    }

    #[test]
    fn price_points_with_a_year_range_and_modelled_price() {
        let scenario = Scenario {
            year_ranges: asts_year_range(),
            modelled: prices(&[("ASTS", "40")]),
            ..Scenario::default()
        };
        assert_eq!(
            labels(&scenario.position()),
            [
                Label::YearHigh,
                Label::HighestPaid,
                Label::BreakEven,
                Label::Current,
                Label::Modelled,
                Label::LowestPaid,
                Label::YearLow,
            ]
        );
    }

    #[test]
    fn price_point_is_measured_against_the_current_price() {
        let position = Scenario::default().position();
        assert_eq!(
            position.price_points[0],
            PricePoint {
                label: Label::HighestPaid,
                price: dec("86.2"),
                from_current: usd("50.22"),
                valuation: Some(Valuation {
                    value: usd("3017"),
                    gain_loss: usd("1392.75"),
                }),
            }
        );
    }

    #[test]
    fn break_even_has_no_value_or_gain_loss() {
        let position = Scenario::default().position();
        assert_eq!(
            point(&position, Label::BreakEven),
            PricePoint {
                label: Label::BreakEven,
                price: dec("46.41"),
                from_current: usd("10.43"),
                valuation: None,
            }
        );
    }

    #[test]
    fn modelled_price_is_applied_to_each_lot_and_the_position() {
        let scenario = Scenario {
            modelled: prices(&[("ASTS", "40")]),
            ..Scenario::default()
        };
        let position = scenario.position();
        assert_eq!(
            position.lots[0].modelled,
            Some(ModelledLot {
                per_share: usd("-46.2"),
                gain_loss: usd("-462"),
            })
        );
        assert_eq!(
            position.modelled,
            Some(ModelledPosition {
                price: dec("40"),
                from_current: usd("4.02"),
                valuation: Valuation {
                    value: usd("1400"),
                    gain_loss: usd("-224.25"),
                },
            })
        );
    }

    #[test]
    fn labels_read_as_the_view_shows_them() {
        let shown: Vec<String> = [
            Label::YearHigh,
            Label::HighestPaid,
            Label::BreakEven,
            Label::Current,
            Label::Modelled,
            Label::LowestPaid,
            Label::YearLow,
        ]
        .iter()
        .map(Label::to_string)
        .collect();
        assert_eq!(
            shown,
            [
                "52-week high",
                "Highest paid",
                "Break-even",
                "Current",
                "Modelled",
                "Lowest paid",
                "52-week low",
            ]
        );
    }
}
