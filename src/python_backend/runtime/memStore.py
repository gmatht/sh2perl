def sh2_memStore(h, offset=0, t=4, v=None):
    p = __sh_mem_parse(h)
    if p is None or p[0] not in __sh_mem:
        return
    i = (p[1] + int(offset or 0)) * sh2_memElemSize(t)
    a = __sh_mem[p[0]]
    if 0 <= i < len(a):
        a[i] = "" if v is None else str(v)
