def sh2_memFree(h):
    p = __sh_mem_parse(h)
    if p is not None and p[0] in __sh_mem:
        del __sh_mem[p[0]]
