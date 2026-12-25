p = "python_backend.rs"
lines = open(p, encoding="utf-8").read().split("\n")

# Locate stmt_inner function boundaries.
open_idx = None
close_idx = None
for i, l in enumerate(lines):
    if l == "    fn stmt_inner(&mut self, s: &IrStmt) {":
        open_idx = i
    if open_idx is not None and l == "    }" and i > open_idx:
        close_idx = i
        break
assert open_idx is not None and close_idx is not None, (open_idx, close_idx)

# Locate the first '            IrStmt::Expr(e) => {' arm.
expr_arm_open = None
for i in range(open_idx, close_idx + 1):
    if lines[i] == "            IrStmt::Expr(e) => {":
        expr_arm_open = i
        break
assert expr_arm_open is not None, "expr arm open not found"

# The expr arm body ends at the line just before the ForEachLine opener.
# The ForEachLine opener is the first '            IrStmt::Ext(node) if ... => {' line
# after expr_arm_open.
for_each_open = None
for i in range(expr_arm_open + 1, close_idx + 1):
    if lines[i].lstrip().startswith("IrStmt::Ext(node) if node.tag() == \"ForEachLine\" => {"):
        for_each_open = i
        break
assert for_each_open is not None, "for_each_open not found"

# The line before for_each_open is the end of the expr arm body (the closer of the
# inner if-let etc). The expr arm itself has NO closer between expr_arm_open and
# for_each_open because the ForEachLine opener replaced it. So we need to insert
# the expr arm closer right before for_each_open.
# But wait -- the expr arm body already ends with the inner if-let closer. The
# expr arm closer should come AFTER that. So we insert it just before for_each_open.

print("expr_arm_open+1", expr_arm_open + 1, repr(lines[expr_arm_open]))
print("for_each_open+1", for_each_open + 1, repr(lines[for_each_open]))

# Region from for_each_open to close_idx inclusive:
print("Region from for_each_open to close_idx:")
for i in range(for_each_open, close_idx + 1):
    print(i + 1, repr(lines[i]))

# Build replacement: expr arm closer + ForEachLine arm + other arm + match close + fn close
replacement = [
    "            }",  # closes expr arm
    "            IrStmt::Ext(node) if node.tag() == \"ForEachLine\" => {",
    "                let fl = node",
    "                    .as_any()",
    "                    .downcast_ref::<crate::shir_nodes::ForEachLine>()",
    "                    .expect(\"tag/type agree\");",
    "                let src = self.expr(&fl.source);",
    "                let var = self.py_ident(&fl.var);",
    "                self.written.insert(fl.var.clone());",
    "                // The shared tolerant reader — a missing file is [] (bash",
    "                // continues on empty stdin) rather than a crash — and it",
    "                // strips the trailing newline, as `read`/`cat` see lines.",
    "                self.need_read_lines = true;",
    "                match &fl.limit {",
    "                    Some(lim) => {",
    "                        // `enumerate` counts iterations, so a body `continue`",
    "                        // cannot desynchronise the limit from the line index.",
    "                        let l = self.expr(lim);",
    "                        self.emit(&format!(",
    "                            \"for __sh_fl_i, {var} in enumerate(__sh_read_lines({src}))\",",
    "                        ));",
    "                        self.depth += 1;",
    "                        self.emit(&format!(\"if __sh_fl_i >= ({l}):\",",
    "                        ));",
    "                        self.depth += 1;",
    "                        self.emit(\"break\");",
    "                        self.depth -= 1;",
    "                    }",
    "                    None => {",
    "                        self.emit(&format!(\"for {var} in __sh_read_lines({src}):\",",
    "                        ));",
    "                        self.depth += 1;",
    "                    }",
    "                }",
    "                self.loop_depth += 1;",
    "                for b in &fl.body {",
    "                    self.stmt(b);",
    "                }",
    "                self.loop_depth -= 1;",
    "                self.depth -= 1;",
    "            }",
    "            other => self.mark_todo(&format!(\"stmt {:?}\", other)),",
    "        }",
    "    }",
]

# Replace from for_each_open to close_idx inclusive.
lines[for_each_open : close_idx + 1] = replacement

open(p, "w", encoding="utf-8").write("\n".join(lines) + "\n")

print("---- context after ----")
for i in range(for_each_open - 3, for_each_open + len(replacement) + 3):
    print(i + 1, repr(lines[i]))
