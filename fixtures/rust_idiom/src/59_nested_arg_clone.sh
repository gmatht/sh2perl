# A clone inside a FUNCTION ARGUMENT must survive: `println!("{}", f(b.clone()))`
# moves `b` into f's `String` parameter, so the next read of `b` still needs the
# binding. A formatting-argument rule that only looked for `println!(` on the
# line dropped that clone and the program failed to compile (E0382).
f() { local t="$1"; echo "t=$t"; }
b=seed
f "$b"
echo "len=${#b}"
echo "b=${b}"
