def sh2_redirect(cap, redirects):
    global __sh_rc
    data = ""
    _has_fd1 = False
    # fd-0 heredoc/herestring: the body IS the command's stdin.
    # Without this the redirect was dropped and the child read the
    # script's own stdin (a subshell heredoc printed nothing —
    # subshell-heredoc-close). chr() keeps the emitted source free
    # of backslash escapes.
    _stdin = None
    for _r in (redirects or []):
        if _r.get('fd') == 0 and _r.get('mode') in ('heredoc', 'heredoc-tabs', 'herestring'):
            _t = _r.get('target', '')
            if isinstance(_t, str):
                _stdin = _t
                if _r.get('mode') == 'heredoc-tabs':
                    _stdin = chr(10).join(_l.lstrip(chr(9)) for _l in _t.split(chr(10)))
                elif _r.get('mode') == 'herestring':
                    _stdin = _t + chr(10)
    _infile = None
    for _r in (redirects or []):
        if _r.get('fd') == 0 and _r.get('mode') == 'r':
            try:
                _infile = open(_r.get('target', ''), 'rb')
            except OSError:
                globals()['__sh_rc'] = 1
                return False
    if isinstance(cap, str):
        data = cap
    else:
        cmd = getattr(cap, '_sh_cmd', None) if cap is not None else None
        if cmd is None and isinstance(cap, (list, tuple)):
            # a captured argv (`__sh_cap(["bash", "-c", …])`)
            # is already runnable: without this the redirect ran
            # NOTHING and returned early, so a heredoc body never
            # reached the child (subshell-heredoc-close).
            cmd = [str(_a) for _a in cap]
        if cmd is None:
            return __sh_rc == 0
        import subprocess as _sp
        try:
            if _infile is not None:
                p = _sp.run(cmd, env=__sh_env(), stdin=_infile, stdout=_sp.PIPE, stderr=_sp.PIPE)
            else:
                p = _sp.run(cmd, env=__sh_env(), input=(None if _stdin is None else _stdin.encode()), stdout=_sp.PIPE, stderr=_sp.PIPE)
        except OSError:
            __sh_rc = 127; return False
        __sh_rc = p.returncode
        data = p.stdout.decode(errors="replace")
    for _r in (redirects or []):
        _fd = _r.get('fd', 1)
        _mode = _r.get('mode', 'w')
        _tgt = _r.get('target', '')
        if _fd == 1 and isinstance(_tgt, str) and _tgt and not _tgt.startswith('&'):
            _has_fd1 = True
            try:
                with open(_tgt, 'ab' if _mode == 'a' else 'wb') as _f:
                    _f.write(data.encode())
            except OSError:
                pass
    # no fd-1 redirect into a file: the command's stdout passes
    # through (bash semantics; the captured value is consumed as
    # the bool only)
    if not _has_fd1 and data:
        sys.stdout.write(data if data.endswith('\n') else data + '\n')
    return __sh_rc == 0
