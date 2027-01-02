def __sh_mem_pos(h):
    p = __sh_mem_parse(h)
    if p is not None:
        return p[1]
    try:
        return int(h) or 0
    except (TypeError, ValueError):
        return 0
