//! Python backend CLI — LIBRARY path (branch `backend/python`).
//!
//! Compiles the python renderer IN (debashl::python_backend) and drives it
//! directly from the parsed ShIR — no `--shir` JSON round-trip. Usage:
//!
//!     otranspilerl-cli --target shir foo.sh       # the JSON contract path (core)
//!     python_backend foo.sh                  # this: library path, in-process
//!
//! Debugging aid: prints the generated python to stdout.

use debashl::Parser;
use std::env;

fn main() {
    let args: Vec<String> = env::args().collect();
    let mut input_path: Option<String> = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--target" => {
                // consume the next argument as the target value, not as a file
                if i + 1 < args.len() {
                    i += 1;
                } else {
                    eprintln!("missing value for --target");
                    std::process::exit(2);
                }
            }
            other if other.starts_with('-') => {
                eprintln!("unsupported flag: {other}");
                std::process::exit(2);
            }
            other => {
                if input_path.is_some() {
                    eprintln!("unexpected extra argument: {other}");
                    std::process::exit(2);
                }
                input_path = Some(other.to_owned());
            }
        }
        i += 1;
    }
    let input_path = input_path.unwrap_or_else(|| {
        eprintln!("usage: python_backend [--target <target>] <file.sh>");
        std::process::exit(2);
        String::new()
    });
    let bytes = std::fs::read(&input_path).expect("read input file");
    // lossy: corpus files may be ISO-8859 (the core frontend reads them the
    // same way — the ShIR JSON for such files must still render)
    let content = String::from_utf8_lossy(&bytes).into_owned();
    let commands = match Parser::new(&content).parse() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("parse error: {e}");
            std::process::exit(2);
        }
    };
    let prog = debashl::shir::ast_to_ir(&commands);
    print!("{}", debashl::python_backend::shir_to_python(&prog));
}

// ---- M6a/M6b independent shape verifier (main) ----
// Mirrors src/python_backend/m6_verifier.rs but as a runnable binary.
// (main_m6 kept as a runnable verifier; invoked separately)
