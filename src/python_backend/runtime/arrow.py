class __sh_arrow:
    __slots__ = ('_sh_cmd',)
    def __init__(self, cmd=None):
        self._sh_cmd = cmd
    def __str__(self):
        c = self._sh_cmd
        if c is None:
            return ""
        import subprocess as _sp
        try:
            out = _sp.check_output(c, env=__sh_env())
        except _sp.CalledProcessError as _e:
            globals()["__sh_rc"] = _e.returncode
            out = _e.output or b""
        except OSError:
            globals()["__sh_rc"] = 127
            out = b""
        globals()["__sh_rc"] = 0
        return out.decode(errors="replace").rstrip("\n")
    def __repr__(self):
        return str(self)
def sh2_arrow(*args):
    return __sh_arrow(args[0] if args else None)
