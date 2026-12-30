//! Python scripting (CPython through pyo3, behind the `python` cargo feature).
//!
//! The interpreter starts the first time a script uses Python (the Script Editor's Python tab
//! or MEL's `python` command), so a session without Python scripts pays nothing for it.
//! `maya.cmds` calls and `maya.mel.eval` run on the same MEL interpreter, scene and host as the
//! MEL that is running, without their own undo checkpoints: the caller takes one per script.

pub mod args;

#[cfg(feature = "python")]
mod imp;

#[cfg(feature = "python")]
pub use imp::exec;

/// Without the `python` feature, scripts get a clear error instead of Python.
#[cfg(not(feature = "python"))]
pub fn exec(_i: &mut inca_core::mel::Interp, _s: &mut inca_core::scene::Scene, _h: &mut dyn inca_core::commands::Host, _src: &str) -> Result<inca_core::mel::Val, String> {
    Err(UNAVAILABLE.into())
}

#[cfg(not(feature = "python"))]
pub const UNAVAILABLE: &str = "This build of Inca has no Python. Build it with `--features python` (CPython 3.10 or newer).";

/// Whether this build can run Python.
pub const AVAILABLE: bool = cfg!(feature = "python");

#[cfg(all(test, feature = "python"))]
mod tests {
    use crate::app::{IncaApp, ScriptLang, Tool};
    use inca_core::mel::Val;
    use inca_core::scene::MsgKind;

    fn test_app() -> IncaApp {
        let cc = eframe::CreationContext::_new_kittest(egui::Context::default());
        IncaApp::new(&cc)
    }
    fn py(app: &mut IncaApp, src: &str) -> Result<Val, String> {
        app.run_script("python script", src, ScriptLang::Python)
    }
    fn nums(v: &Val) -> Vec<f64> {
        v.list().iter().map(|x| x.num()).collect()
    }

    /// maya.cmds, maya.mel.eval and MEL's `python` share one interpreter, scene and host.
    #[test]
    fn cmds_mel_and_python_share_the_interpreter() {
        let mut app = test_app();
        py(&mut app, "import maya.cmds as cmds\nfrom maya import mel\nbox = cmds.polyCube(width=2, sy=3, n='box')\ncmds.move(1, 2, 3, 'box', r=True)\nmel.eval('global string $fromPy = \"hi\";')\nprint('made', box[0])").unwrap();
        assert_eq!(app.s.get_attr_f(&app.s.find("box").unwrap(), "ty"), 2.0);
        assert_eq!(app.run_mel("q", "getAttr polyCube1.width;").unwrap().num(), 2.0);
        assert_eq!(app.run_mel("q", "getAttr polyCube1.subdivisionsHeight;").unwrap().num(), 3.0);
        assert!(app.script_log.iter().any(|(k, l)| *k == MsgKind::Info && l == "made box"), "{:?}", app.script_log);
        // variables persist between runs, and an expression returns its value
        assert_eq!(nums(&py(&mut app, "cmds.xform(box[0], q=True, t=True, ws=True)").unwrap()), vec![1.0, 2.0, 3.0]);
        assert_eq!(py(&mut app, "mel.eval('$fromPy')").unwrap(), Val::Str("hi".into()));
        // MEL -> Python -> MEL -> Python
        assert_eq!(app.run_mel("m", "python(\"len(cmds.ls('box'))\");").unwrap(), Val::Int(1));
        assert_eq!(app.run_mel("m", "python(\"mel.eval('python(\\\"20 + 22\\\")')\");").unwrap(), Val::Int(42));
        // UI commands reach the app like MEL's
        py(&mut app, "cmds.setToolTo('moveSuperContext')").unwrap();
        assert_eq!(app.tool, Tool::Move);
    }

    /// A script is one undo step however many commands it runs.
    #[test]
    fn a_script_is_one_undo_step() {
        let mut app = test_app();
        app.run_mel("make", "polyCube -n loopBox;").unwrap();
        let n = app.s.undo_stack.len();
        py(&mut app, "import maya.cmds as cmds\nfor i in range(10000):\n    cmds.setAttr('loopBox.tx', i)").unwrap();
        assert_eq!(app.s.undo_stack.len(), n + 1);
        let id = app.s.find("loopBox").unwrap();
        assert_eq!(app.s.get_attr_f(&id, "tx"), 9999.0);
        app.s.undo();
        assert_eq!(app.s.get_attr_f(&id, "tx"), 0.0);
        // a script that changes nothing leaves no step
        py(&mut app, "x = 1 + 1").unwrap();
        assert_eq!(app.s.undo_stack.len(), n);
    }

    /// Save to Shelf stores a Python script as MEL `python "..."`; it must run unchanged.
    #[test]
    fn shelf_mel_runs_the_python_script() {
        let mut app = test_app();
        let src = "import maya.cmds as cmds\ns = 'quote \" back \\\\ tab\\t end'\nshelfBox = cmds.polyCube(n='shelfBox')\nprint(s)";
        let mel = crate::windows::python_as_mel(src);
        app.run_mel("shelf", &mel).unwrap();
        assert!(app.s.find("shelfBox").is_some());
        assert!(app.script_log.iter().any(|(_, l)| l == "quote \" back \\ tab\t end"), "{mel}\n{:?}", app.script_log);
    }

    /// Command errors raise RuntimeError with a traceback; Python errors do not escape.
    #[test]
    fn errors_come_back_as_tracebacks() {
        let mut app = test_app();
        let e = py(&mut app, "import maya.cmds as cmds\ncmds.setAttr('noSuchNode.tx', 1)").unwrap_err();
        assert!(e.contains("RuntimeError") && e.contains("noSuchNode") && e.contains("line 2"), "{e}");
        let e = py(&mut app, "def (").unwrap_err();
        assert!(e.contains("SyntaxError"), "{e}");
        let e = py(&mut app, "raise SystemExit(3)").unwrap_err();
        assert!(e.contains("SystemExit"), "{e}");
        let e = app.run_mel("m", "python(\"1/0\");").unwrap_err();
        assert!(e.contains("ZeroDivisionError"), "{e}");
        // outside a running script (another thread) maya.cmds refuses instead of crashing
        py(&mut app, "import threading\nout = []\ndef f():\n    try:\n        cmds.ls()\n    except RuntimeError as e:\n        out.append(str(e))\nt = threading.Thread(target=f)\nt.start()\nt.join()").unwrap();
        let out = py(&mut app, "out").unwrap();
        assert!(out.list().first().is_some_and(|m| m.str().contains("only run from a script")), "{out:?}");
    }
}
