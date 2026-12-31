def sh2_capture(*args):
    if args:
        a = args[0]
        return a if isinstance(a, str) else str(a)
    cmd = globals().get("__sh_last_cmd")
    if cmd is None:
        return ""
    import subprocess as _sp
    try:
        out = _sp.check_output(cmd, env=__sh_env())
    except Exception:
        return ""
    return out.decode(errors="replace").rstrip("\n")
