def sh2_listVar(name):
    name = str(name or "")
    if name in ("@", "*"):
        return list(sys.argv[1:])
    return list(__sh_arrays.get(name, []))
