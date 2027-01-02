def sh2_fnValue(name, args):
    fn = globals().get(str(name))
    if not callable(fn):
        return ""
    import io, contextlib
    buf = io.StringIO()
    try:
        with contextlib.redirect_stdout(buf):
            res = fn(*(list(args or [])))
    except Exception:
        globals()["__sh_rc"] = 1
        return ""
    out = buf.getvalue()
    if out:
        return out.rstrip("\n")
    # a function whose body ends in `echo` lowers to
    # `return <text>` (the echo-as-value transform), so a
    # STATEMENT-level call produced no output at all while bash
    # printed the echo. The buffer still wins when the function
    # really wrote to stdout: bash output is the echoes, and the
    # return value is only a status.
    if isinstance(res, str):
        return res.rstrip("\n")
    # numeric echoes lower to the same `return <value>` shape
    # (`echo $((x * y))`); bool is excluded because a function
    # ending in a test does not print True in bash.
    if isinstance(res, (int, float)) and not isinstance(res, bool):
        return str(res)
    return ""
