# odd-lots

A TUI for tracking unrealized gain/loss data on stock lots. Current & historic prices from [Finnhub](https://finnhub.io).

## Setup

Expects `FINNHUB_API_KEY` to be available. You can [get an API key here](https://finnhub.io/dashboard), and the free tier is more than sufficient for this app's needs.

Expects lot data to be available at `~/Library/Application Support/com.banterability.odd-lots/lots.json`. Otherwise the app opens in an empty state. You can add new lots directly from the interface.

To use a different lots file, pass its path with `--file`, as in `cargo run -- --file path/to/lots.json`.

## Usage

```
cargo run
```

Fetches the current price of each security in the lots file, then opens a full-screen view. The summary starts sorted by gain/loss at the current price, highest gain first.

![The full-screen view in a terminal. A summary table lists SPY, IVV and QQQ with shares, current price, value, cost basis, gain/loss in green or red, and a price bar for each. Below it, a pane for SPY shows its price points from 52-week high to lowest paid, then its seven lots divided into long-term and short-term. A status line along the bottom lists the keys.](docs/tui-main.png)

### The Price Bar

![Three price bars. On the first, a green dot sits to the right of an upright break-even mark, with a green line between them. On the second, the green dot is right beside the mark. On the third, a red dot sits to the left of the mark with a red line between them, and a yellow diamond further right marks a modelled price. Each bar is dashed at its left end.](docs/price-bar.png)

Each symbol in the summary has a bar that puts its prices on one scale, lowest on the left.

| | |
| --- | --- |
| Thin line | The 52-week range |
| Heavy line | The range of prices paid |
| Dashed line | A price paid or modelled that lies outside the 52-week range |
| `┃` | Break-even |
| `●` | Current price |
| `◆` | Modelled price |

The current price, and the stretch between it and break-even, are green at or above break-even and red below. In the bars above, the first is at a gain, the second is just above break-even, and the third is at a loss with a modelled price above break-even.

A symbol has no bar when Finnhub returns no 52-week range for it.


### Navigation / Commands
| Key | |
| --- | --- |
| `↑`/`↓` or `k`/`j` | Select a symbol for the detail pane |
| `PgUp` `PgDn` | Scroll the lot table |
| `s` | Sort by gain/loss or alphabetically by symbol |
| `a` | Add a new lot |
| `m` | Set a modelled price for the selected symbol |
| `r` | Refresh prices |
| `o` | Show the lots file in Finder |
| `q` | Quit |

### Modelling prices

`m` allows you to enter a manual price for the selected symbol to see what the position would be worth there. Press Enter on an empty line to clear it.

![The pane for IVV while a modelled price of $750 is typed into the status line. Its price table has a Modelled row between Highest paid and Current, and its lot table has a Modelled/Share column showing each lot's gain or loss per share at that price.](docs/modelling-a-price.png)

While a price is modelled, the detail pane's price table has a row for it and the lot table shows each lot's gain/loss at that price. The summary adds each symbol's value and gain/loss at its modelled price, counting any symbol without one at its current price, and marks the modelled price with `◆` on the price bar. Modelled prices aren't saved; they last until you quit.

### Add a lot

Pressing `a` opens a modal to add a new lot. Leave the date or symbol empty to use today's date or the currently selected symbol. Esc to cancel.

![The modal for adding a lot, drawn over the panes. Date, Symbol and Price are answered with 2026-12-05, NVDA and $150.00, and 10 is being typed for Shares.](docs/add-lot.png)

New lots are persisted to the lots file, which will be created if it doesn't already exist.

## CI

```sh
cargo test                                     # run the tests
cargo fmt --check                              # run the formatter
cargo clippy --all-targets -- --deny warnings  # lint, treating warnings as errors
```
