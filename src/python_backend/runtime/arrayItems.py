def sh2_arrayItems(name):
    # `${name[*]}` in OUTPUT position: bash joins the words
    # with IFS (a space) and an unset array is EMPTY —
    # returning a list printed `[]` (brace-expansion-fail).
    return " ".join(str(_e) for _e in __sh_arrays.get(str(name), []))
