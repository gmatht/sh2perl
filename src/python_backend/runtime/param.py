def sh2_param(op, key, *rest):
    key = str(key or "")
    a = rest[0] if len(rest) > 0 else ""
    b = rest[1] if len(rest) > 1 else ""
    if '[' in key and key.endswith(']'):
        name, _, idx = key.partition('[')
        idx = idx[:-1]
        arr = __sh_arrays.get(name)
        if arr is not None:
            try:
                k = int(idx)
                return str(arr[k]) if -len(arr) <= k < len(arr) else ""
            except Exception:
                return ""
        v = __sh_store.get(name, "")
        v = "" if v is None else str(v)
        try:
            k = int(idx)
            return v[k] if -len(v) <= k < len(v) else ""
        except Exception:
            return ""
    v = __sh_store.get(key, "")
    v = "" if v is None else str(v)
    if op == "len":
        return str(len(v))
    if op == "^^":
        return v.upper()
    if op == ",,":
        return v.lower()
    if op == "^":
        return v[:1].upper() + v[1:] if v else ""
    if op == ",":
        return v[:1].lower() + v[1:] if v else ""
    if op in ("#", "##", "%", "%%"):
        import fnmatch
        pat = str(a)
        if op in ("#", "##"):
            best = 0
            for i in range(len(v) + 1):
                if fnmatch.fnmatch(v[:i], pat):
                    best = i
                    if op == "#":
                        break
            return v[best:]
        best = len(v)
        for i in range(len(v), -1, -1):
            if fnmatch.fnmatch(v[i:], pat):
                best = i
                if op == "%":
                    break
        return v[:best]
    if op in ("/", "//"):
        import fnmatch
        pat = str(a); repl = str(b)
        out = []; i = 0
        while i < len(v):
            m = 0
            for L in range(len(v) - i, 0, -1):
                if fnmatch.fnmatch(v[i:i+L], pat):
                    m = L; break
            if m:
                out.append(repl); i += m
                if op == "/":
                    out.append(v[i:]); break
            else:
                out.append(v[i]); i += 1
        return "".join(out)
    if op in (":-", "-"):
        return v if v != "" else str(a)
    if op in (":=", "="):
        if v == "":
            __sh_store[key] = str(a); return str(a)
        return v
    if op in (":+", "+"):
        return str(a) if v != "" else ""
    if op == "slice":
        try:
            off = int(float(str(a))) if str(a).strip() else 0
        except Exception:
            off = 0
        if str(b).strip() == "":
            return v[off:]
        try:
            ln = int(float(str(b)))
        except Exception:
            ln = 0
        return v[off:off+ln]
    return v
