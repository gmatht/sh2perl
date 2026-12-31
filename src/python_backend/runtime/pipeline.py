def sh2_pipeline(stages):
    global __sh_rc
    out = ""
    for st in (stages or []):
        if isinstance(st, str):
            out = st
        elif st is not None:
            cmd = getattr(st, '_sh_cmd', None)
            if cmd is not None:
                import subprocess as _sp
                try:
                    p = _sp.run(cmd, env=__sh_env(), stdout=_sp.PIPE, stderr=_sp.PIPE)
                    out = p.stdout.decode(errors="replace")
                    __sh_rc = p.returncode
                except OSError:
                    __sh_rc = 127
    globals()["__sh_last_cmd"] = out.rstrip("\n")
    return out.rstrip("\n")
