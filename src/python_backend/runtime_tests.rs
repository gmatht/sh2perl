//! Per-helper checks for the Python runtime templates under
//! `python_backend/runtime/` (M7).
//!
//! Each template is an ordinary Python source file loaded with `include_str!`
//! into `Render::RUNTIME`.  These tests keep that table honest: every entry
//! has a real file, every file is the exact text the table embeds, and every
//! template is valid Python syntax according to `python3`.

use super::Render;
use std::process::Command;

fn runtime_dir() -> String {
    format!("{}/src/python_backend/runtime", env!("CARGO_MANIFEST_DIR"))
}

fn template_path(name: &str) -> String {
    format!("{}/{}.py", runtime_dir(), name)
}

#[test]
fn runtime_templates_match_their_files_and_compile() {
    let dir = runtime_dir();
    for (name, body) in Render::RUNTIME {
        let path = template_path(name);
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("missing runtime template {path} for {name}: {e}"));
        assert_eq!(
            text, *body,
            "include_str! body for {name} differs from {path}"
        );
        assert!(
            text.ends_with('\n'),
            "runtime template {name} must end with a newline"
        );
        assert!(
            text.contains("def ") || text.contains("class "),
            "runtime template {name} defines nothing"
        );
        // Compile without writing __pycache__ into the source tree.
        let out = Command::new("python3")
            .arg("-c")
            .arg("import sys; compile(open(sys.argv[1], encoding='utf-8').read(), sys.argv[1], 'exec')")
            .arg(&path)
            .output()
            .unwrap_or_else(|e| panic!("python3 failed to start for {name}: {e}"));
        assert!(
            out.status.success(),
            "runtime template {name} is not valid Python:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    assert!(!Render::RUNTIME.is_empty());
    assert_eq!(
        Render::RUNTIME.len(),
        std::fs::read_dir(&dir)
            .expect("runtime template dir")
            .filter(|e| {
                e.as_ref()
                    .map(|d| d.path().extension().map(|x| x == "py").unwrap_or(false))
                    .unwrap_or(false)
            })
            .count(),
        "every runtime template file must be registered in Render::RUNTIME"
    );
}

#[test]
fn runtime_body_lookup_returns_each_template() {
    for (name, body) in Render::RUNTIME {
        assert_eq!(
            Render::runtime_body(name),
            Some(*body),
            "runtime_body({name}) does not return its template"
        );
    }
    assert_eq!(Render::runtime_body("__not_a_runtime_helper__"), None);
}
