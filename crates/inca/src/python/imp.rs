//! The pyo3 side of Python scripting: the native `_inca` module and the running context.

use super::args::{mel_args, Arg};
use inca_core::commands::Host;
use inca_core::mel::{Interp, Val};
use inca_core::scene::{MsgKind, Scene};
use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyDict, PyList, PyString, PyTuple};
use std::cell::{Cell, RefCell};
use std::ffi::CString;
use std::sync::OnceLock;

/// What `maya.cmds` runs on: the interpreter, scene and host of the script that is running.
///
/// The pointers come from the `&mut` borrows [`exec`] holds while Python runs, and are only
/// used on this thread inside that call. A nested run (MEL `python` inside `mel.eval` inside a
/// script) pushes its own context and puts the outer one back when it returns.
#[derive(Clone, Copy)]
struct Ctx {
    i: *mut Interp,
    s: *mut Scene,
    h: *mut (dyn Host + 'static),
}

thread_local! {
    static CTX: Cell<Option<Ctx>> = const { Cell::new(None) };
}

struct Restore(Option<Ctx>);
impl Drop for Restore {
    fn drop(&mut self) {
        CTX.with(|c| c.set(self.0));
    }
}

/// The `_run` function of the bootstrap, created on first use.
static RUNNER: OnceLock<Py<PyAny>> = OnceLock::new();

/// print() output of this thread's script waiting for the Script Editor:
/// the partial stdout and stderr lines, and the finished lines.
#[derive(Default)]
struct Out {
    out: String,
    err: String,
    lines: Vec<(MsgKind, String)>,
}

thread_local! {
    static OUT: RefCell<Out> = RefCell::new(Out::default());
}

/// Run Python source in `__main__` on this interpreter, scene and host. An expression returns
/// its value; a Python exception comes back as `Err` with its traceback.
pub fn exec(i: &mut Interp, s: &mut Scene, h: &mut dyn Host, src: &str) -> Result<Val, String> {
    let h: *mut (dyn Host + '_) = h;
    // SAFETY: only the lifetime is erased; the context is removed before this call returns.
    let h: *mut (dyn Host + 'static) = unsafe { std::mem::transmute(h) };
    let ctx = Ctx { i: i as *mut Interp, s: s as *mut Scene, h };
    let r = {
        let _restore = Restore(CTX.with(|c| c.replace(Some(ctx))));
        Python::attach(|py| -> PyResult<Result<Val, String>> {
            let (ok, v): (bool, Bound<'_, PyAny>) = runner(py)?.call1((src,))?.extract()?;
            Ok(if ok { Ok(to_val(&v)) } else { Err(v.extract::<String>()?) })
        })
    };
    flush_output(s, true);
    r.unwrap_or_else(|e| Err(e.to_string()))
}

fn runner(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    if let Some(r) = RUNNER.get() {
        return Ok(r.bind(py).clone());
    }
    let m = PyModule::new(py, "_inca")?;
    m.add_function(wrap_pyfunction!(call, &m)?)?;
    m.add_function(wrap_pyfunction!(mel, &m)?)?;
    m.add_function(wrap_pyfunction!(write, &m)?)?;
    m.add_function(wrap_pyfunction!(commands, &m)?)?;
    py.import("sys")?.getattr("modules")?.set_item("_inca", &m)?;
    let code = CString::new(include_str!("bootstrap.py")).expect("bootstrap has no NUL");
    let boot = PyModule::from_code(py, &code, c"<inca bootstrap>", c"_inca_bootstrap")?;
    let run = boot.getattr("_run")?;
    let _ = RUNNER.set(run.clone().unbind());
    Ok(run)
}

/// Run `f` on the context of the running script.
fn with_ctx<R>(f: impl FnOnce(&mut Interp, &mut Scene, &mut dyn Host) -> R) -> PyResult<R> {
    let Some(c) = CTX.with(|c| c.get()) else {
        return Err(PyRuntimeError::new_err("Inca commands can only run from a script Inca is running (not from another thread or after it returns)."));
    };
    // SAFETY: see `Ctx`; this thread is inside `exec`, which owns these borrows.
    let (i, s, h) = unsafe { (&mut *c.i, &mut *c.s, &mut *c.h) };
    // keep print() output in order with the messages of the command
    flush_output(s, false);
    Ok(f(i, s, h))
}

fn flush_output(s: &mut Scene, partial: bool) {
    OUT.with_borrow_mut(|o| {
        if partial {
            if !o.out.is_empty() {
                let l = std::mem::take(&mut o.out);
                o.lines.push((MsgKind::Info, l));
            }
            if !o.err.is_empty() {
                let l = std::mem::take(&mut o.err);
                o.lines.push((MsgKind::Error, l));
            }
        }
        for (k, l) in o.lines.drain(..) {
            s.msg(k, l);
        }
    });
}

/// `_inca.call(name, args, kwargs)`: one `maya.cmds` command.
#[pyfunction]
fn call<'py>(py: Python<'py>, name: &str, args: &Bound<'py, PyTuple>, kwargs: &Bound<'py, PyDict>) -> PyResult<Bound<'py, PyAny>> {
    let pos: Vec<Arg> = args.iter().map(|a| to_arg(&a)).collect();
    let mut kw = vec![];
    for (k, v) in kwargs.iter() {
        kw.push((k.extract::<String>()?, to_arg(&v)));
    }
    let vals = mel_args(name, &pos, &kw);
    match with_ctx(|i, s, h| i.call_cmd(s, h, name, vals))? {
        Ok(v) => to_py(py, &v),
        Err(e) => Err(PyRuntimeError::new_err(e)),
    }
}

/// `maya.mel.eval(source)`.
#[pyfunction]
fn mel<'py>(py: Python<'py>, source: &str) -> PyResult<Bound<'py, PyAny>> {
    match with_ctx(|i, s, h| i.run(s, h, source))? {
        Ok(v) => to_py(py, &v),
        Err(e) => Err(PyRuntimeError::new_err(e)),
    }
}

/// `sys.stdout` / `sys.stderr` writes: whole lines go to the Script Editor. Output from a
/// thread that is not running an Inca script (a Python `threading` thread) goes to the
/// process's own stdout / stderr instead.
#[pyfunction]
fn write(text: &str, err: bool) {
    use std::io::Write;
    if CTX.with(|c| c.get()).is_none() {
        let _ = if err { std::io::stderr().write_all(text.as_bytes()) } else { std::io::stdout().write_all(text.as_bytes()) };
        return;
    }
    OUT.with_borrow_mut(|o| {
        let Out { out, err: errb, lines } = o;
        let (buf, kind) = if err { (errb, MsgKind::Error) } else { (out, MsgKind::Info) };
        buf.push_str(text);
        while let Some(p) = buf.find('\n') {
            let line: String = buf.drain(..=p).collect();
            lines.push((kind.clone(), line.trim_end_matches(['\n', '\r']).to_string()));
        }
    });
}

/// The names `maya.cmds` offers: Inca's MEL commands.
#[pyfunction]
fn commands() -> Vec<String> {
    let mut v: Vec<String> = inca_core::commands::CORE_COMMANDS
        .iter()
        .copied()
        .chain(inca_core::primitives::GEN_INFO.iter().map(|g| g.ty))
        .chain(crate::app::UI_COMMANDS.iter().copied())
        .filter(|n| n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .map(String::from)
        .collect();
    v.sort();
    v.dedup();
    v
}

fn to_arg(o: &Bound<'_, PyAny>) -> Arg {
    if o.is_none() {
        Arg::None
    } else if o.is_instance_of::<PyBool>() {
        Arg::Bool(o.is_truthy().unwrap_or(false))
    } else if let Ok(i) = o.extract::<i64>() {
        Arg::Int(i)
    } else if let Ok(f) = o.extract::<f64>() {
        Arg::Float(f)
    } else if o.is_instance_of::<PyString>() {
        Arg::Str(o.extract::<String>().unwrap_or_default())
    } else if let Ok(items) = o.extract::<Vec<Bound<'_, PyAny>>>() {
        Arg::List(items.iter().map(to_arg).collect())
    } else {
        // anything else (a Maya-style object with __str__) passes as its text
        Arg::Str(o.str().map(|s| s.to_string()).unwrap_or_default())
    }
}

fn to_val(o: &Bound<'_, PyAny>) -> Val {
    match to_arg(o) {
        Arg::None => Val::None,
        Arg::Bool(b) => Val::Int(b as i64),
        Arg::Int(i) => Val::Int(i),
        Arg::Float(f) => Val::Float(f),
        Arg::Str(s) => Val::Str(s),
        Arg::List(_) => Val::Array(o.extract::<Vec<Bound<'_, PyAny>>>().unwrap_or_default().iter().map(to_val).collect()),
    }
}

fn to_py<'py>(py: Python<'py>, v: &Val) -> PyResult<Bound<'py, PyAny>> {
    Ok(match v {
        Val::None => py.None().into_bound(py),
        Val::Int(i) => i.into_pyobject(py)?.into_any(),
        Val::Float(f) => f.into_pyobject(py)?.into_any(),
        Val::Str(s) => PyString::new(py, s).into_any(),
        Val::Vec3(a) => PyList::new(py, a)?.into_any(),
        Val::Array(a) => PyList::new(py, a.iter().map(|x| to_py(py, x)).collect::<PyResult<Vec<_>>>()?)?.into_any(),
    })
}
