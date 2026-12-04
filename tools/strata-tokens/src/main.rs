//! `strata-tokens` (spec 27.4): converts Figma variables (the JSON of the variables REST
//! endpoint) into tokens for `style.kdl` and back.
//!
//! ```text
//! strata-tokens import variables.json [--id ID] [--name NAME] [--extends BASE]
//!     [--collection NAME] > style.kdl
//! strata-tokens export style.kdl [--name NAME] > variables.json
//! ```
//!
//! What cannot be carried over is listed on standard error.

mod convert;
mod figma;

use std::process::ExitCode;

/// The command, the file and the options; unknown or incomplete options are an error.
fn parse<'a>(
    args: &'a [String],
    allowed: &[&str],
) -> Result<std::collections::BTreeMap<&'a str, &'a str>, String> {
    let mut options = std::collections::BTreeMap::new();
    let mut rest = args.iter();
    while let Some(key) = rest.next() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("unknown option {key}"));
        }
        let value = rest.next().ok_or_else(|| format!("{key} needs a value"))?;
        options.insert(key.as_str(), value.as_str());
    }
    Ok(options)
}

fn run(args: &[String]) -> Result<String, String> {
    let usage = "usage: strata-tokens import <variables.json> [--id ID] [--name NAME] \
                 [--extends BASE] [--collection NAME] | export <style.kdl> [--name NAME]";
    let (command, path, rest) = match args {
        [c, p, rest @ ..] => (c.as_str(), p.as_str(), rest),
        _ => return Err(usage.to_owned()),
    };
    let allowed: &[&str] = match command {
        "import" => &["--id", "--name", "--extends", "--collection"],
        "export" => &["--name"],
        _ => return Err(usage.to_owned()),
    };
    let options = parse(rest, allowed).map_err(|e| format!("{e}\n{usage}"))?;
    let option = |key: &str| options.get(key).copied();
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let mut notes = Vec::new();
    let out = match command {
        "import" => {
            let json: serde_json::Value =
                serde_json::from_slice(&bytes).map_err(|e| format!("{path}: {e}"))?;
            let vars = figma::read(&json, option("--collection"))?;
            let header = convert::Header {
                id: option("--id").unwrap_or("imported"),
                name: option("--name").unwrap_or("Imported"),
                extends: option("--extends").unwrap_or(""),
            };
            convert::to_style(&vars, &header, &mut notes)
        }
        "export" => {
            let style =
                strata::resource::style::parse(&bytes).map_err(|e| format!("{path}: {e}"))?;
            let name = option("--name").unwrap_or(&style.name);
            let (modes, vars) = convert::from_style(&style, &mut notes);
            let json = figma::write(name, &modes, &vars);
            serde_json::to_string_pretty(&json).map_err(|e| e.to_string())? + "\n"
        }
        _ => return Err(usage.to_owned()),
    };
    for n in notes {
        log(&format!("note: {n}"));
    }
    Ok(out)
}

#[expect(
    clippy::print_stderr,
    reason = "notes and errors for the person running the tool"
)]
fn log(message: &str) {
    eprintln!("strata-tokens: {message}");
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(out) => {
            use std::io::Write as _;
            // the result goes to standard output, to be redirected into a file
            let mut stdout = std::io::stdout().lock();
            if stdout
                .write_all(out.as_bytes())
                .and_then(|()| stdout.flush())
                .is_err()
            {
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            log(&e);
            ExitCode::FAILURE
        }
    }
}
