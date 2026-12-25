//! Model-as-oracle driver for the quoting model.
//!
//! `harness/model-oracle.sh` compiles the model's executable twin
//! (`harness/model-oracle/quoting_twin.rs`, transcribed from
//! `proofs/verus/shir_native_quoting.rs`) and compares it with the live
//! source function for one mode of that model:
//!
//!   perl     -> `perl_quote` body (the model proves the body, not the quotes)
//!   tr       -> `tr_set_escape`
//!   bre      -> `regex_escape_literal`
//!   capture  -> `decode_capture_escapes` (`REFUSED` when it returns None)
//!   echo     -> `decode_echo_escapes` (`REFUSED` when it returns None)
//!
//! Driven by the harness, inert without the environment:
//!   MODEL_ORACLE_CORPUS=<hex lines> MODEL_ORACLE_MODE=<mode> MODEL_ORACLE_OUT=<lines>
use super::{decode_capture_escapes, decode_echo_escapes, perl_quote, regex_escape_literal,
            tr_set_escape};
use std::io::{BufRead, Write};

fn hex_decode(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    if b.len() % 2 != 0 {
        return None;
    }
    let nyb = |c: u8| -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        }
    };
    let mut v = Vec::with_capacity(b.len() / 2);
    let mut i = 0;
    while i < b.len() {
        v.push(nyb(b[i])? << 4 | nyb(b[i + 1])?);
        i += 2;
    }
    Some(v)
}

fn hex_encode(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len() * 2);
    for x in b {
        s.push_str(&format!("{x:02x}"));
    }
    s
}

/// The live transform's answer for one mode, in the twin's wire form.
fn live(mode: &str, s: &str) -> String {
    match mode {
        "perl" => {
            let q = perl_quote(s);
            assert!(
                q.len() >= 2 && q.starts_with('"') && q.ends_with('"'),
                "perl_quote must wrap the body in two literals: {q:?}"
            );
            hex_encode(q[1..q.len() - 1].as_bytes())
        }
        "tr" => hex_encode(tr_set_escape(s).as_bytes()),
        "bre" => hex_encode(regex_escape_literal(s).as_bytes()),
        "capture" => match decode_capture_escapes(s) {
            Some(v) => hex_encode(v.as_bytes()),
            None => "REFUSED".to_string(),
        },
        "echo" => match decode_echo_escapes(s) {
            Some(v) => hex_encode(v.as_bytes()),
            None => "REFUSED".to_string(),
        },
        other => panic!("unknown MODEL_ORACLE_MODE {other:?}"),
    }
}

#[test]
fn model_oracle_quoting_mode() {
    let Some(corpus) = std::env::var_os("MODEL_ORACLE_CORPUS") else {
        eprintln!("model-oracle: MODEL_ORACLE_CORPUS unset; nothing to drive");
        return;
    };
    let mode = std::env::var("MODEL_ORACLE_MODE").expect("MODEL_ORACLE_MODE");
    let out_path = std::env::var_os("MODEL_ORACLE_OUT").expect("MODEL_ORACLE_OUT");
    let f = std::fs::File::open(&corpus).expect("corpus file");
    let mut out = std::fs::File::create(&out_path).expect("output file");
    let mut n = 0usize;
    for line in std::io::BufReader::new(f).lines() {
        let line = line.expect("corpus line");
        let bytes = hex_decode(line.trim()).expect("hex corpus line");
        let s = String::from_utf8(bytes).expect("corpus is UTF-8");
        writeln!(out, "{}", live(&mode, &s)).expect("write");
        n += 1;
    }
    assert!(n > 0, "the corpus must not be empty");
}
