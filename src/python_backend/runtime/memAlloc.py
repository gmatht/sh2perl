def sh2_memAlloc(size):
    global __sh_mem_seq
    __sh_mem_seq += 1
    n = int(float(str(size or 0)))
    n = n if n > 0 else 0
    __sh_mem[__sh_mem_seq] = [0] * n
    return "\x01mem:%d:0" % __sh_mem_seq
