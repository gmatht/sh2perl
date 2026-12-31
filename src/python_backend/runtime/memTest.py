def sh2_memTest(op, a, b):
    pa = __sh_mem_pos(a)
    pb = __sh_mem_pos(b)
    return {'<': pa < pb, '<=': pa <= pb, '>': pa > pb, '>=': pa >= pb, '==': pa == pb, '!=': pa != pb}.get(op, False)
