def sh2_setVar(name, value):
    __sh_store[name] = "" if value is None else str(value)
