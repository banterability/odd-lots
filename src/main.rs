use std::env;
use std::error::Error;
use std::ffi::OsString;
use std::path::{self, Path, PathBuf};
use std::process::ExitCode;

use odd_lots::show;

const LOTS_PATH: &str = "data/lots.json";
const USAGE: &str = "usage: oddlots [--file <path>]; press a in the view to add a lot";
const NO_DEFAULT: &str = "couldn't find a home directory to keep lots in; pass --file <path>";

fn main() -> ExitCode {
    let args: Vec<OsString> = env::args_os().skip(1).collect();
    let default = Some(PathBuf::from(LOTS_PATH));
    let result: Result<(), Box<dyn Error>> = match lots_path(&args, default) {
        Ok(path) => show::run(&path),
        Err(usage) => Err(usage.into()),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn lots_path(args: &[OsString], default: Option<PathBuf>) -> Result<PathBuf, String> {
    match args {
        [] => default.ok_or_else(|| NO_DEFAULT.to_string()),
        [flag, file] if flag == "--file" && !file.is_empty() => path::absolute(file)
            .map_err(|error| format!("couldn't resolve {}: {error}", Path::new(file).display())),
        _ => Err(USAGE.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    fn default() -> Option<PathBuf> {
        Some(PathBuf::from("/default/lots.json"))
    }

    #[test]
    fn with_no_arguments_the_lots_are_in_the_default_file() {
        assert_eq!(lots_path(&args(&[]), default()), Ok(default().unwrap()));
    }

    #[test]
    fn file_names_a_different_file() {
        let elsewhere = PathBuf::from("/elsewhere/lots.json");
        assert_eq!(
            lots_path(&args(&["--file", "/elsewhere/lots.json"]), default()),
            Ok(elsewhere.clone())
        );
        assert_eq!(
            lots_path(&args(&["--file", "/elsewhere/lots.json"]), None),
            Ok(elsewhere)
        );
    }

    #[test]
    fn a_relative_file_is_found_from_the_working_directory() {
        let expected = env::current_dir().unwrap().join("data/lots.fake.json");
        assert_eq!(
            lots_path(&args(&["--file", "data/lots.fake.json"]), default()),
            Ok(expected)
        );
    }

    #[test]
    fn with_no_default_it_asks_for_a_file() {
        assert_eq!(lots_path(&args(&[]), None), Err(NO_DEFAULT.to_string()));
    }

    #[test]
    fn anything_else_gets_the_usage() {
        let wrong: [&[&str]; 5] = [
            &["add"],
            &["--file"],
            &["--file", ""],
            &["--file", "a.json", "b.json"],
            &["-f", "a.json"],
        ];
        for wrong in wrong {
            assert_eq!(
                lots_path(&args(wrong), default()),
                Err(USAGE.to_string()),
                "{wrong:?}"
            );
        }
    }
}
