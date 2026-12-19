//! Entry point shared by the `rxidel` and `xidel` binaries.

use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

use crate::cli::{parse_cli, CliOutcome};
use crate::engine::Engine;
use crate::output::{self, OutputOptions, Record};
use crate::runtime::{load_module_file, Runtime};

pub fn run_cli() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let outcome = match parse_cli(&args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("rxidel: error: {}", e);
            eprintln!("Try `rxidel --help` for usage information.");
            return ExitCode::from(2);
        }
    };
    let cli = match outcome {
        CliOutcome::Help(text) => {
            print!("{}", text);
            return ExitCode::SUCCESS;
        }
        CliOutcome::Version(text) => {
            println!("{}", text);
            return ExitCode::SUCCESS;
        }
        CliOutcome::Run(cli) => cli,
    };
    let mut runtime = Runtime::new(cli.runtime_config);
    runtime.request_options = cli.http_defaults.clone();
    for c in &cli.load_cookies {
        if let Err(e) = runtime.http.load_cookies(c) {
            if !cli.engine_options.silent {
                eprintln!("rxidel: warning: {}", e);
            }
        }
    }
    // Pre-load modules listed with --module.
    let modules = runtime.config.cli_modules.clone();
    for (prefix, path) in modules {
        let prefix_opt = prefix.as_deref();
        if let Err(e) = load_module_file(&mut runtime, &path, prefix_opt) {
            if !cli.engine_options.silent {
                eprintln!("rxidel: warning: {}", e);
            }
        }
    }
    let mut engine = Engine::new(runtime, cli.output, cli.engine_options);
    let result = engine.execute(&cli.program);
    if let Err(e) = result {
        if !engine.options.silent {
            eprintln!("rxidel: error: {}", e);
        }
        return ExitCode::from(1);
    }
    if cli.in_place {
        if let Err(e) = write_in_place(&engine.records, &engine.output) {
            if !engine.options.silent {
                eprintln!("rxidel: error: {}", e);
            }
            return ExitCode::from(1);
        }
    } else {
        let rendered = output::render_bytes(&engine.records, &engine.output);
        if !rendered.is_empty() {
            let mut stdout = std::io::stdout();
            stdout
                .write_all(&rendered)
                .map_err(|e| format!("cannot write stdout: {}", e))
                .ok();
        }
    }
    if let Some(path) = &cli.save_cookies {
        if let Err(e) = engine.runtime.http.save_cookies(path) {
            if !engine.options.silent {
                eprintln!("rxidel: warning: {}", e);
            }
        }
    }
    ExitCode::SUCCESS
}

fn write_in_place(records: &[Record], opts: &OutputOptions) -> Result<(), String> {
    let mut groups: Vec<(Option<String>, Vec<Record>)> = Vec::new();
    for record in records {
        let source = record.source.clone();
        if let Some((_, group)) = groups.iter_mut().find(|(key, _)| *key == source) {
            group.push(record.clone());
        } else {
            groups.push((source, vec![record.clone()]));
        }
    }

    let mut stdout = std::io::stdout();
    for (source, group) in groups {
        let rendered = output::render_bytes(&group, opts);
        match source {
            None => {
                if !rendered.is_empty() {
                    stdout
                        .write_all(&rendered)
                        .map_err(|e| format!("cannot write stdout: {}", e))?;
                }
            }
            Some(source) => {
                if source.starts_with("http://") || source.starts_with("https://") {
                    return Err(format!(
                        "cannot use --in-place with non-file input `{}`",
                        source
                    ));
                }
                let path = Path::new(&source);
                if !path.is_file() {
                    return Err(format!(
                        "cannot use --in-place with non-file input `{}`",
                        source
                    ));
                }
                std::fs::write(path, &rendered)
                    .map_err(|e| format!("cannot write `{}`: {}", source, e))?;
            }
        }
    }
    stdout
        .flush()
        .map_err(|e| format!("cannot write stdout: {}", e))?;
    Ok(())
}
