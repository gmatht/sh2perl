def sh2_arith(s=None):
    global __sh_rc
    if s is None:
        return ""
    s = str(s).strip()
    if not s:
        return ""
    try:
        import re as _re
        t = _re.sub(r'\$([a-zA-Z_][a-zA-Z0-9_]*)',
            lambda m: str(__sh_store.get(m.group(1), "")), s)
        t = _re.sub(r'\$([0-9]+)',
            lambda m: str(sys.argv[int(m.group(1))
                if len(sys.argv) > int(m.group(1)) else 0]), t)
        return str(eval(t, {"__builtins__": {}, 'int': int, 'True': True, 'False': False}))
    except Exception:
        __sh_rc = 1
        return ""
