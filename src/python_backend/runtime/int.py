def sh2_int(v):
    try:
        return int(float(str(v)))
    except Exception:
        return 0
