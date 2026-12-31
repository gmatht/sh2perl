def sh2_block(body):
    global __sh_rc
    if body is None:
        return False
    if isinstance(body, str):
        if body:
            sys.stdout.write(body if body.endswith("\n") else body + "\n")
        return __sh_rc == 0
    cmd = getattr(body, '_sh_cmd', None)
    if cmd is None:
        return False
    import subprocess as _sp
    try:
        p = _sp.run(cmd, env=__sh_env(), stdout=_sp.PIPE, stderr=_sp.PIPE)
    except OSError:
        __sh_rc = 127; return False
    __sh_rc = p.returncode
    if p.stdout:
        sys.stdout.write(p.stdout.decode(errors="replace"))
    return p.returncode == 0
