def sh2_memAdvance(h, n):
    p = __sh_mem_parse(h)
    if p is None:
        return h
    return "\x01mem:%d:%d" % (p[0], p[1] + int(n or 0))
