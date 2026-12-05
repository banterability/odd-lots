use std::fmt;
use std::thread;
use std::time::Duration;

use rust_decimal::Decimal;
use serde::Deserialize;

use crate::portfolio::YearRange;

const BASE_URL: &str = "https://api.finnhub.io/api/v1";
const TIMEOUT: Duration = Duration::from_secs(5);

/// The status and body of a response, or why there wasn't one.
pub type Response = Result<(u16, String), String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quote {
    pub price: Decimal,
    pub day_high: Decimal,
    pub day_low: Decimal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Fetch { what: String, reason: String },
    NoPrice { symbol: String },
    NoYearRange { symbol: String },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Fetch { what, reason } => write!(f, "couldn't fetch {what}: {reason}"),
            Error::NoPrice { symbol } => write!(f, "no price for {symbol} from Finnhub"),
            Error::NoYearRange { symbol } => {
                write!(f, "no 52-week range for {symbol} from Finnhub")
            }
        }
    }
}

impl std::error::Error for Error {}

#[derive(Default, Deserialize)]
struct QuoteBody {
    #[serde(default, with = "rust_decimal::serde::float_option")]
    c: Option<Decimal>,
    #[serde(default, with = "rust_decimal::serde::float_option")]
    h: Option<Decimal>,
    #[serde(default, with = "rust_decimal::serde::float_option")]
    l: Option<Decimal>,
}

#[derive(Default, Deserialize)]
struct MetricBody {
    #[serde(default)]
    metric: Metric,
}

#[derive(Default, Deserialize)]
struct Metric {
    #[serde(
        default,
        rename = "52WeekHigh",
        with = "rust_decimal::serde::float_option"
    )]
    high: Option<Decimal>,
    #[serde(
        default,
        rename = "52WeekLow",
        with = "rust_decimal::serde::float_option"
    )]
    low: Option<Decimal>,
}

#[derive(Deserialize)]
struct ErrorBody {
    error: Option<String>,
}

pub fn last_quote(
    symbol: &str,
    get: impl Fn(&str, &[(&str, &str)]) -> Response,
) -> Result<Quote, Error> {
    let params = [("symbol", symbol)];
    let body = fetch(symbol, "/quote", &params, get)?;
    let quote: QuoteBody = serde_json::from_str(&body).unwrap_or_default();

    // An unknown symbol comes back as a 200 with every field zeroed.
    let price = positive(quote.c).ok_or_else(|| Error::NoPrice {
        symbol: symbol.to_string(),
    })?;
    // The day's range has to include the price, so the price stands in for a
    // high or low that's missing.
    Ok(Quote {
        price,
        day_high: positive(quote.h).unwrap_or(price),
        day_low: positive(quote.l).unwrap_or(price),
    })
}

pub fn year_range(
    symbol: &str,
    get: impl Fn(&str, &[(&str, &str)]) -> Response,
) -> Result<YearRange, Error> {
    let what = format!("{symbol} 52-week range");
    let params = [("symbol", symbol), ("metric", "all")];
    let body = fetch(&what, "/stock/metric", &params, get)?;
    let metric = serde_json::from_str::<MetricBody>(&body)
        .unwrap_or_default()
        .metric;

    match (positive(metric.high), positive(metric.low)) {
        (Some(high), Some(low)) => Ok(YearRange { high, low }),
        _ => Err(Error::NoYearRange {
            symbol: symbol.to_string(),
        }),
    }
}

pub fn get(path: &str, params: &[(&str, &str)], token: &str) -> Response {
    get_from(BASE_URL, path, params, token)
}

fn get_from(base: &str, path: &str, params: &[(&str, &str)], token: &str) -> Response {
    let mut response = ureq::get(format!("{base}{path}"))
        .header("X-Finnhub-Token", token)
        .query_pairs(params.iter().copied())
        .config()
        .timeout_global(Some(TIMEOUT))
        .http_status_as_error(false)
        .max_redirects(0)
        .build()
        .call()
        .map_err(|error| error.to_string())?;
    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .read_to_string()
        .map_err(|error| error.to_string())?;
    Ok((status, body))
}

fn fetch(
    what: &str,
    path: &str,
    params: &[(&str, &str)],
    get: impl Fn(&str, &[(&str, &str)]) -> Response,
) -> Result<String, Error> {
    let failed = |reason: String| Error::Fetch {
        what: what.to_string(),
        reason,
    };
    let (status, body) = get(path, params).map_err(failed)?;
    if status == 200 {
        return Ok(body);
    }

    let message = serde_json::from_str::<ErrorBody>(&body)
        .ok()
        .and_then(|body| body.error);
    Err(failed(match message {
        Some(message) => format!("{message} (HTTP {status})"),
        None => format!("(HTTP {status})"),
    }))
}

/// Runs `fetch` for every symbol at once, each on a thread of its own, and
/// returns the results in the order of `symbols`.
pub fn for_all<T: Send>(symbols: &[&str], fetch: impl Fn(&str) -> T + Sync) -> Vec<(String, T)> {
    thread::scope(|scope| {
        let fetch = &fetch;
        let fetches: Vec<_> = symbols
            .iter()
            .map(|&symbol| scope.spawn(move || fetch(symbol)))
            .collect();
        symbols
            .iter()
            .zip(fetches)
            .map(|(symbol, fetch)| {
                let result = fetch.join().expect("a fetch doesn't panic");
                (symbol.to_string(), result)
            })
            .collect()
    })
}

fn positive(number: Option<Decimal>) -> Option<Decimal> {
    number.filter(|n| *n > Decimal::ZERO)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::{Condvar, Mutex};

    use super::*;
    use crate::test_support::dec;

    const QUOTE: &str = r#"{"c":30.22,"d":-5.4,"dp":-15.16,"h":35.07,"l":28.98,"o":34.945,"pc":35.62,"t":1793904389}"#;
    const METRIC: &str = r#"{"metric":{"52WeekHigh":133.8599,"52WeekHighDate":"2026-05-28","52WeekLow":34.87,"52WeekLowDate":"2026-11-04"},"metricType":"all","series":{},"symbol":"ASTS"}"#;

    fn responds(status: u16, body: &str) -> impl Fn(&str, &[(&str, &str)]) -> Response + '_ {
        move |_path, _params| Ok((status, body.to_string()))
    }

    /// Answers 200 with `body`, noting each request as `path?key=value&…`.
    fn recording<'a>(
        body: &'a str,
        seen: &'a RefCell<Vec<String>>,
    ) -> impl Fn(&str, &[(&str, &str)]) -> Response + 'a {
        move |path, params| {
            let query: Vec<String> = params.iter().map(|(k, v)| format!("{k}={v}")).collect();
            seen.borrow_mut()
                .push(format!("{path}?{}", query.join("&")));
            Ok((200, body.to_string()))
        }
    }

    fn message<T: fmt::Debug>(result: Result<T, Error>) -> String {
        result.unwrap_err().to_string()
    }

    /// Answers one request on a local port with `reply`. Returns the base URL
    /// to send it to and a handle that gives back the request's head, line by
    /// line.
    fn serve_once(reply: String) -> (String, thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let head = BufReader::new(&stream)
                .lines()
                .map(Result::unwrap)
                .take_while(|line| !line.is_empty())
                .collect();
            (&stream).write_all(reply.as_bytes()).unwrap();
            head
        });
        (base, server)
    }

    #[test]
    fn for_all_returns_each_result_with_its_symbol_in_order() {
        assert_eq!(
            for_all(&["ASTS", "BKSY"], |symbol| symbol.to_lowercase()),
            [
                ("ASTS".to_string(), "asts".to_string()),
                ("BKSY".to_string(), "bksy".to_string()),
            ]
        );
    }

    #[test]
    fn for_all_runs_every_fetch_at_once() {
        // Each fetch waits for all three to be under way, for up to a second,
        // and answers whether they were.
        let under_way = Mutex::new(0);
        let another = Condvar::new();
        let overlapped = |_: &str| {
            let mut count = under_way.lock().unwrap();
            *count += 1;
            another.notify_all();
            let (count, _) = another
                .wait_timeout_while(count, Duration::from_secs(1), |count| *count < 3)
                .unwrap();
            *count == 3
        };
        let overlapped: Vec<bool> = for_all(&["A", "B", "C"], overlapped)
            .into_iter()
            .map(|(_, overlapped)| overlapped)
            .collect();
        assert_eq!(overlapped, [true, true, true]);
    }

    #[test]
    fn quote_has_the_last_price_and_todays_range() {
        assert_eq!(
            last_quote("ASTS", responds(200, QUOTE)),
            Ok(Quote {
                price: dec("30.22"),
                day_high: dec("35.07"),
                day_low: dec("28.98"),
            })
        );
    }

    #[test]
    fn quote_requests_the_symbol() {
        let seen = RefCell::new(Vec::new());
        last_quote("ASTS", recording(QUOTE, &seen)).unwrap();
        assert_eq!(*seen.borrow(), ["/quote?symbol=ASTS"]);
    }

    #[test]
    fn quote_prices_can_be_whole_numbers() {
        let body = r#"{"c":18,"h":19,"l":17,"pc":16.77,"t":1793904415}"#;
        assert_eq!(
            last_quote("BKSY", responds(200, body)),
            Ok(Quote {
                price: dec("18"),
                day_high: dec("19"),
                day_low: dec("17"),
            })
        );
    }

    #[test]
    fn quote_without_a_range_for_the_day_uses_its_price() {
        let body = r#"{"c":30.22,"h":0,"l":null}"#;
        assert_eq!(
            last_quote("ASTS", responds(200, body)),
            Ok(Quote {
                price: dec("30.22"),
                day_high: dec("30.22"),
                day_low: dec("30.22"),
            })
        );
    }

    #[test]
    fn unknown_symbol_has_no_price() {
        let body = r#"{"c":0,"d":null,"dp":null,"h":0,"l":0,"o":0,"pc":0,"t":0}"#;
        assert_eq!(
            message(last_quote("ZZZZZQ", responds(200, body))),
            "no price for ZZZZZQ from Finnhub"
        );
    }

    #[test]
    fn a_reply_that_is_not_json_has_no_price() {
        assert_eq!(
            message(last_quote("ASTS", responds(200, "<html></html>"))),
            "no price for ASTS from Finnhub"
        );
    }

    #[test]
    fn api_error_carries_finnhubs_message() {
        let body = r#"{"error":"Invalid API key."}"#;
        assert_eq!(
            message(last_quote("ASTS", responds(401, body))),
            "couldn't fetch ASTS: Invalid API key. (HTTP 401)"
        );
    }

    #[test]
    fn unreadable_error_carries_the_status() {
        let body = "<html><body>502 Bad Gateway</body></html>";
        assert_eq!(
            message(last_quote("ASTS", responds(502, body))),
            "couldn't fetch ASTS: (HTTP 502)"
        );
    }

    #[test]
    fn network_error_carries_the_reason() {
        let unreachable = |_: &str, _: &[(&str, &str)]| Err("host not found".to_string());
        assert_eq!(
            message(last_quote("ASTS", unreachable)),
            "couldn't fetch ASTS: host not found"
        );
    }

    #[test]
    fn year_range_comes_from_basic_financials() {
        let seen = RefCell::new(Vec::new());
        assert_eq!(
            year_range("ASTS", recording(METRIC, &seen)),
            Ok(YearRange {
                high: dec("133.8599"),
                low: dec("34.87"),
            })
        );
        assert_eq!(*seen.borrow(), ["/stock/metric?symbol=ASTS&metric=all"]);
    }

    #[test]
    fn year_range_for_unknown_symbol_is_missing() {
        let body = r#"{"metric":{},"metricType":"all","series":{},"symbol":"ZZZZZQ"}"#;
        assert_eq!(
            message(year_range("ZZZZZQ", responds(200, body))),
            "no 52-week range for ZZZZZQ from Finnhub"
        );
    }

    #[test]
    fn year_range_api_error_says_what_failed() {
        let body = r#"{"error":"Invalid API key"}"#;
        assert_eq!(
            message(year_range("ASTS", responds(401, body))),
            "couldn't fetch ASTS 52-week range: Invalid API key (HTTP 401)"
        );
    }

    #[test]
    fn get_sends_the_token_in_a_header() {
        let (base, server) = serve_once("HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_string());
        get_from(&base, "/quote", &[("symbol", "ASTS")], "key").unwrap();

        let head = server.join().unwrap();
        assert_eq!(head[0], "GET /quote?symbol=ASTS HTTP/1.1");
        let token = head.iter().find_map(|line| {
            let (name, value) = line.split_once(": ")?;
            name.eq_ignore_ascii_case("X-Finnhub-Token")
                .then_some(value)
        });
        assert_eq!(token, Some("key"));
    }

    #[test]
    fn get_does_not_follow_redirects() {
        let nowhere = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let (base, _) = serve_once(format!(
            "HTTP/1.1 301 Moved Permanently\r\nLocation: http://{nowhere}/quote\r\nContent-Length: 0\r\n\r\n"
        ));
        assert_eq!(
            get_from(&base, "/quote", &[], "key"),
            Ok((301, String::new()))
        );
    }
}
