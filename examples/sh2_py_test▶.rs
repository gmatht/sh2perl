fn main() {
    use std::io::Write;
    let tmp = std::env::temp_dir().join("sh2_py_test_out");
    let _ = std::fs::create_dir_all(&tmp);
    let cases = [
        ("063_18_complex_here_string.sh", "sh2perl/examples/063_18_complex_here_string.sh"),
        ("parse-herestring.sh", "sh2perl/examples/parse-herestring.sh"),
    ];
    for (name, src) in cases {
        let src_path = std::path::Path::new(src);
        let txt = std::fs::read_to_string(src_path).expect("read");
        let py = otranspilerl::python_backend::shir_to_python(
            &otranspilerl::shir::ast_to_ir(&otranspilerl::Parser::new(&txt).parse().expect("parse"))
        );
        let py_path = tmp.join(name.replace(".sh", ".py"));
        std::fs::write(&py_path, &py).expect("write py");
        let sh_out = std::process::Command::new("bash").arg(src_path).output().expect("bash");
        let py_out = std::process::Command::new("python3").arg(&py_path).output().expect("python3");
        let sh_stdout = String::from_utf8_lossy(&sh_out.stdout);
        let py_stdout = String::from_utf8_lossy(&py_out.stdout);
        let sh_rc = sh_out.status.code().unwrap_or(-1);
        let py_rc = py_out.status.code().unwrap_or(-1);
        let ok = sh_stdout == py_stdout && sh_rc == py_rc;
        println!("== {} ==", name);
        println!("bash_rc={} py_rc={}", sh_rc, py_rc);
        println!("bash_stdout={:?}", sh_stdout);
        println!("python_stdout={:?}", py_stdout);
        println!("stdout_match={} rc_match={}", ok && sh_rc == py_rc, sh_rc == py_rc);
        println!("sh contains __sh_bash_in(={}  bash -c={}",
            py.contains("__sh_bash_in("),
            py.contains("\"bash\", \"-c\"") || py.contains("bash -c")
        );
        println!("sh contains __sh_here(={}",
            py.contains("__sh_here(")
        );
        if !ok {
            std::process::exit(2);
        }
        let _ = std::fs::remove_file(&py_path);
    }
}
