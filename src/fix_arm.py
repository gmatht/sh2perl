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

# Locate match s { opener.
match_open = None
for i in range(open_idx, close_idx + 1):
    if lines[i] == "        match s {":
        match_open = i
        break
assert match_open is not None

# Locate the ForEachLine opener.
for_each_open = None
for i in range(match_open + 1, close_idx + 1):
    if lines[i].lstrip().startswith("IrStmt::Ext(node) if node.tag() == \"ForEachLine\" => {"):
        for_each_open = i
        break
assert for_each_open is not None

print("match_open+1", match_open + 1, repr(lines[match_open]))
print("for_each_open+1", for_each_open + 1, repr(lines[for_each_open]))

# The ForEachLine arm is currently at 16 spaces (indent 16), but it must be at 12
# spaces to be a proper match arm. Let's verify.
fe_indent = len(lines[for_each_open]) - len(lines[for_each_open].lstrip(" "))
print("fe_indent", fe_indent)

# It's at 16, should be 12. Also the E0425 error is because `if` is not allowed
# directly after a match arm pattern without a guard `=>` or a block.
# The fix: move the ForEachLine arm to the correct position (after all other arms)
# and at the correct indent (12 spaces). But first, let's see what's BEFORE for_each_open.
print("Lines before for_each_open:")
for i in range(match_open, for_each_open):
    print(i + 1, repr(lines[i]))
