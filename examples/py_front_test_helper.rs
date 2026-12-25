
use debashl::frontend::python_frontend::{self, test_helper_query};
use debashl::shir;
fn main() {
    let src = std::env::args().nth(1).expect("sh file");
    let tree = python_frontend::parse_file(&src).expect("parse");
    let ir = shir::ast_to_ir(&tree).expect("to ir");
    let q = test_helper_query(&ir);
    println!("QUERY:{}", serde_json::to_string(&q).unwrap());
    // not a real exec; just print the sh-derived HANDLER that front-end
    // will later want to run as bash -c fragments inside the file.
    let frags = python_frontend::test_helper_fragments(&ir);
    for f in frags {
        println!("FRAG:{}", f);
    }
}
