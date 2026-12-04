use std::error::Error;
use std::path::Path;
use std::process::ExitCode;

use odd_lots::show;

const LOTS_PATH: &str = "data/lots.json";

fn main() -> ExitCode {
    let result: Result<(), Box<dyn Error>> = if std::env::args().len() > 1 {
        Err("oddlots takes no arguments; press a in the view to add a lot".into())
    } else {
        show::run(Path::new(LOTS_PATH))
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
