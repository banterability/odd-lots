use std::io;
use std::path::Path;
use std::process::ExitCode;

use odd_lots::{add, show};

const LOTS_PATH: &str = "data/lots.json";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        [] => show::run(Path::new(LOTS_PATH)),
        ["add"] => {
            let today = jiff::ZonedDateTime::now().date();
            let mut input = io::stdin().lock();
            add::run(Path::new(LOTS_PATH), today, &mut input, &mut io::stdout())
        }
        _ => Err("usage: oddlots [add]".into()),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
