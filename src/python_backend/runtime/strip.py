__SH_GLOB_RX = {}
def __sh_glob_rx(pat):
    import re
    cls_map = {'alnum': '0-9A-Za-z', 'alpha': 'A-Za-z',
               'blank': ' \t', 'cntrl': '\x00-\x1f\x7f',
               'digit': '0-9', 'graph': '!-~', 'lower': 'a-z',
               'print': ' -~', 'punct': r'!-/:-@\[-`{-~',
               'space': r'\s', 'upper': 'A-Z',
               'xdigit': '0-9A-Fa-f'}
    out = ['(?s)\\A']
    i = 0
    n = len(pat)
    while i < n:
        c = pat[i]
        if c == '*':
            out.append('.*'); i += 1
        elif c == '?':
            out.append('.'); i += 1
        elif c == '[':
            j = i + 1
            neg = False
            if j < n and pat[j] in '!^':
                neg = True; j += 1
            body = []
            first = True
            closed = False
            while j < n:
                if pat[j] == ']' and not first:
                    closed = True; j += 1; break
                if pat.startswith('[:', j):
                    k = pat.find(':]', j + 2)
                    if k != -1:
                        body.append(cls_map.get(pat[j+2:k], ''))
                        j = k + 2; first = False; continue
                body.append(re.escape(pat[j]))
                j += 1; first = False
            if closed:
                out.append('[' + ('^' if neg else '') + ''.join(body) + ']')
                i = j
            else:
                out.append('\\['); i += 1
        elif c == '\\' and i + 1 < n:
            out.append(re.escape(pat[i+1])); i += 2
        else:
            out.append(re.escape(c)); i += 1
    out.append('\\Z')
    return ''.join(out)
def __sh_glob_match(s, pat):
    # shell glob semantics, not fnmatch: `[!...]` negates and
    # `[[:space:]]` is a POSIX class (fnmatch reads both
    # literally, so `${v##*[![:space:]]}` never matched)
    rx = __SH_GLOB_RX.get(pat)
    if rx is None:
        import re
        rx = re.compile(__sh_glob_rx(pat))
        __SH_GLOB_RX[pat] = rx
    return rx.match(s) is not None
def sh2_strip(v, pat, which):
    if which == 'p':
        m = 0
        for i in range(1, len(v)+1):
            if __sh_glob_match(v[:i], pat):
                m = i; break
        return v[m:]
    if which == 'P':
        m = 0
        for i in range(1, len(v)+1):
            if __sh_glob_match(v[:i], pat):
                m = i
        return v[m:]
    if which == 's':
        n = len(v)
        for i in range(len(v)-1, -1, -1):
            if __sh_glob_match(v[i:], pat):
                n = i; break
        return v[:n]
    # 'S' longest suffix: the SMALLEST i whose tail matches
    # (no break — the descending scan must keep overwriting n;
    # breaking on the first hit is the SHORTEST suffix, i.e. '%')
    n = len(v)
    for i in range(len(v)-1, -1, -1):
        if __sh_glob_match(v[i:], pat):
            n = i
    return v[:n]
