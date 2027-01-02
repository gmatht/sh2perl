__sh_shopt_state = {'extglob': False, 'nocasematch': False}
def sh2_shopt(name, on_off):
    if name in __sh_shopt_state:
        __sh_shopt_state[name] = bool(on_off)
    return True
