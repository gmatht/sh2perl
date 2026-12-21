# Array-element value read paths in the C backend

## Paths

### 1. `"arrayIndex"` call arm in `value_c`

**Location:** `src/c_backend.rs`, `value_c` function, match arm for `func == "arrayIndex"`.

**What it covers:** The `arrayIndex(arr, key)` call expression. This is the ESTree-path and backend-neutral way to read an array element. It calls `self.array_index_read(&name, &key)`.

**What it does not cover:** It does not render `IrExpr::Index` nodes directly. It only handles the `"arrayIndex"` function call.

### 2. `array_index_read` function

**Location:** `src/c_backend.rs`, `fn array_index_read(&mut self, var: &str, key: &str)`.

**What it covers:** The common rendering logic for array element reads. It handles:
- Undeclared arrays (returns `""` after decls are done)
- Assoc arrays (uses `_sh_assoc_get`)
- Int-homed arrays with constant keys (native numeric read)
- String arrays with constant keys (the `((i < id_len && id[i]) ? id[i] : "")` pattern)
- String arrays with dynamic keys (evaluates key into a temp, then reads)

**What it does not cover:** It is a helper function, not a top-level entry point. It is called by both the `"arrayIndex"` arm in `value_c` and the `IrExpr::Index` arm in `expr`.

### 3. First-element path in `getVar`/arrays branch

**Location:** `src/c_backend.rs`, `value_c` function, match arm for `func == "getVar"` when the variable is in `self.arrays`.

**What it covers:** `${arr}` (getVar on an array variable) renders the first element: `((arr_len > 0 && arr[0]) ? arr[0] : "")`. This is the value context for a bare array variable.

**What it does not cover:** It does not handle indexed reads (`${arr[0]}`) or assoc reads (`${m[key]}`). Those go through `arrayIndex` or `IrExpr::Index`.

## Does `value_c` render `IrExpr::Index` directly?

**No.** `value_c` does not have a match arm for `IrExpr::Index`. The `IrExpr::Index` node is rendered by the `expr` function (not `value_c`), which has a match arm for `IrExpr::Index` that calls `self.array_index_read(var, &k)`.

The split is by design:
- `value_c` handles string-valued expressions (the VALUE context for string stores)
- `expr` handles general C expressions (including `IrExpr::Index` for element reads)

Both converge on `array_index_read` for the actual element read logic. The `"arrayIndex"` call is the ESTree-path way to trigger this; `IrExpr::Index` is the core-IR way. They are two entry points into the same helper.
