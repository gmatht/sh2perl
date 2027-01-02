def sh2_test(s):
    t = str(s or "").split()
    if len(t) == 3:
        a, op, b = t
        va = __sh_test_val(a)
        vb = __sh_test_val(b)
        if op in ('-gt', '-lt', '-ge', '-le'):
            try:
                return {'-gt': va > vb, '-lt': va < vb, '-ge': va >= vb, '-le': va <= vb}[op]
            except TypeError:
                return False
        return {'-eq': va == vb, '=': va == vb, '==': va == vb, '-ne': va != vb, '!=': va != vb}.get(op, False)
    if len(t) == 2 and t[0] == '-n':
        return bool(__sh_test_val(t[1]))
    if len(t) == 2 and t[0] == '-z':
        return not bool(__sh_test_val(t[1]))
    if len(t) == 1:
        return bool(__sh_test_val(t[0]))
    return False
