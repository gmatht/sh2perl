def __sh_test_val(x):
    x = str(x).strip().strip("\"")
    if x.startswith('$'):
        return sh2_getVar(x[1:])
    try:
        return int(x)
    except ValueError:
        return x
