# `printf -v NAME` writes NAME by word into the store: a literal written
# earlier is not NAME's value (no constant fold across the builtin), and the
# result is TEXT, not a shell integer (no numeric home parsing the format's
# output).
b=seed
pv=1
printf -v pv '%s' "$b"
echo "pv=$pv"
printf -v qv '%s' "x$pv"
echo "qv=$qv"
