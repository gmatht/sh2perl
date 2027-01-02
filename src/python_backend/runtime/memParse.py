def __sh_mem_parse(h):
    h = str(h or "")
    if not h.startswith("\x01mem:"):
        return None
    r = h[5:].split(':')
    if len(r) != 2:
        return None
    try:
        return int(r[0]), int(r[1])
    except ValueError:
        return None
