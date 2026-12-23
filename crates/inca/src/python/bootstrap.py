# Inca's Python bootstrap: runs once, the first time a script uses Python.
#
# It builds the `maya`, `maya.cmds` and `maya.mel` modules on top of the native `_inca`
# module, sends print() and tracebacks to the Script Editor and defines `_run`, which the
# Python tab and MEL's `python` command call. Every `cmds` call goes through Inca's MEL
# interpreter, so undo, shelves and hotkeys see the same commands as MEL.

import sys
import traceback
import types

import __main__
import _inca


class _Stream:
    """sys.stdout / sys.stderr: lines go to the Script Editor's history."""

    def __init__(self, err):
        self._err = err

    def write(self, text):
        _inca.write(str(text), self._err)
        return len(text)

    def flush(self):
        pass

    def isatty(self):
        return False


sys.stdout = _Stream(False)
sys.stderr = _Stream(True)


def _command(name):
    def command(*args, **kwargs):
        return _inca.call(name, args, kwargs)

    command.__name__ = command.__qualname__ = name
    command.__module__ = "maya.cmds"
    command.__doc__ = "Runs the MEL command `%s`. Flags take their long or short names." % name
    return command


maya = types.ModuleType("maya")
maya.__path__ = []
cmds = types.ModuleType("maya.cmds", "Maya commands, run through Inca's MEL interpreter.")
for _name in _inca.commands():
    setattr(cmds, _name, _command(_name))
mel = types.ModuleType("maya.mel", "Run MEL from Python.")


def _mel_eval(source):
    """Runs MEL source and returns the value of its last statement."""
    return _inca.mel(source)


_mel_eval.__name__ = _mel_eval.__qualname__ = "eval"
mel.eval = _mel_eval
maya.cmds = cmds
maya.mel = mel
sys.modules.update({"maya": maya, "maya.cmds": cmds, "maya.mel": mel})


def _run(source):
    """Runs a script in __main__, like Maya's Script Editor: variables persist between runs.

    An expression returns its value (so MEL's `python "1 + 2"` gives 3); statements return
    None. Returns (True, value) or (False, traceback text).
    """
    scope = __main__.__dict__
    try:
        try:
            code = compile(source, "<maya console>", "eval")
        except SyntaxError:
            code = None
        if code is not None:
            return True, eval(code, scope)
        exec(compile(source, "<maya console>", "exec"), scope)
        return True, None
    except BaseException:
        kind, value, tb = sys.exc_info()
        # drop this function's own frame from the traceback
        return False, "".join(traceback.format_exception(kind, value, tb.tb_next)).rstrip()
