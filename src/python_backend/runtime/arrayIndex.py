def sh2_arrayIndex(name, key):
    try:
        return str(__sh_arrays.get(name, [])[int(key)])
    except Exception:
        return ""
