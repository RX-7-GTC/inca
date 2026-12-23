//! `maya.cmds` argument mapping: Python positionals and keyword flags to MEL command arguments.
//!
//! Kept free of pyo3 so the default build tests it too. The number of values a flag takes comes
//! from the central flag table ([`inca_core::commands::flag_arity`]), so `polyCube(width=2)`,
//! `xform(q=True, t=True)` and `curve(p=[(0, 0, 0), (1, 0, 0)])` map like their MEL forms.
#![cfg_attr(not(feature = "python"), allow(dead_code))]

use inca_core::commands::flag_arity;
use inca_core::mel::Val;

/// A Python value, as far as MEL arguments care.
#[derive(Clone, Debug, PartialEq)]
pub enum Arg {
    None,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    List(Vec<Arg>),
}

impl Arg {
    fn scalar(&self) -> Option<Val> {
        match self {
            Arg::Bool(b) => Some(Val::Int(*b as i64)),
            Arg::Int(i) => Some(Val::Int(*i)),
            Arg::Float(f) => Some(Val::Float(*f)),
            Arg::Str(s) => Some(Val::Str(s.clone())),
            Arg::None | Arg::List(_) => None,
        }
    }
    /// The scalars of a value, nested lists flattened.
    fn flat(&self, out: &mut Vec<Val>) {
        match self {
            Arg::List(l) => l.iter().for_each(|a| a.flat(out)),
            Arg::None => {}
            a => out.extend(a.scalar()),
        }
    }
    fn truthy(&self) -> bool {
        match self {
            Arg::None => false,
            Arg::Bool(b) => *b,
            Arg::Int(i) => *i != 0,
            Arg::Float(f) => *f != 0.0,
            Arg::Str(s) => !s.is_empty(),
            Arg::List(l) => !l.is_empty(),
        }
    }
}

/// MEL arguments for `cmd(*pos, **kw)`: positionals first, then flags.
///
/// Flags come last because MEL's parser gives a flag it does not know one value, so a
/// positional after such a flag would be taken as its value.
pub fn mel_args(cmd: &str, pos: &[Arg], kw: &[(String, Arg)]) -> Vec<Val> {
    let mut out = vec![];
    for a in pos {
        a.flat(&mut out);
    }
    // query mode: a flag set to True asks for that value, so it takes none (Maya's rule)
    let is_query = |k: &str| k == "q" || k == "query";
    let query = kw.iter().any(|(k, v)| is_query(k) && v.truthy());
    if query {
        // before the other flags, wherever the call has it: MEL's parser only knows it is a
        // query once it has read -q, and until then `-t` would take the flags after it as values
        out.push(Val::Str("-q".into()));
    }
    for (k, v) in kw.iter().filter(|(k, _)| !query || !is_query(k)) {
        let flag = || Val::Str(format!("-{k}"));
        let arity = flag_arity(cmd, k);
        match v {
            Arg::None => {}
            Arg::Bool(b) => {
                if query || arity == Some(0) {
                    if *b {
                        out.push(flag());
                    }
                } else {
                    // a flag that takes a value (`ch=False` is `-ch 0`)
                    out.push(flag());
                    out.push(Val::Int(*b as i64));
                }
            }
            Arg::List(items) => {
                let nested = items.iter().any(|a| matches!(a, Arg::List(_)));
                match arity {
                    // a multi-use flag: `ls(type=["mesh", "joint"])` is `-type mesh -type joint`,
                    // `curve(p=[(0, 0, 0), (1, 0, 0)])` is `-p 0 0 0 -p 1 0 0`
                    Some(1) if !nested => items.iter().filter_map(Arg::scalar).for_each(|v| {
                        out.push(flag());
                        out.push(v);
                    }),
                    _ if nested => {
                        for item in items {
                            out.push(flag());
                            item.flat(&mut out);
                        }
                    }
                    Some(n) if n > 1 => {
                        let mut vals = vec![];
                        v.flat(&mut vals);
                        for chunk in vals.chunks(n) {
                            out.push(flag());
                            out.extend(chunk.iter().cloned());
                        }
                    }
                    _ => {
                        // a flag missing from the table takes one value: pass a triple as one
                        // vector, anything else as one array
                        let mut vals = vec![];
                        v.flat(&mut vals);
                        out.push(flag());
                        match vals.as_slice() {
                            [x, y, z] if [x, y, z].iter().all(|v| matches!(v, Val::Int(_) | Val::Float(_))) => out.push(Val::Vec3([x.num(), y.num(), z.num()])),
                            [one] => out.push(one.clone()),
                            _ => out.push(Val::Array(vals)),
                        }
                    }
                }
            }
            a => {
                out.push(flag());
                out.extend(a.scalar());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use inca_core::commands::NoHost;
    use inca_core::mel::Interp;
    use inca_core::scene::Scene;

    fn s(v: &str) -> Arg {
        Arg::Str(v.into())
    }
    fn kw(k: &str, v: Arg) -> (String, Arg) {
        (k.into(), v)
    }
    fn words(v: &[Val]) -> String {
        v.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn flags_follow_the_central_table() {
        // arity-0 flags are bare, False drops them; value flags keep their value
        assert_eq!(words(&mel_args("ls", &[], &[kw("sl", Arg::Bool(true)), kw("long", Arg::Bool(false))])), "-sl");
        assert_eq!(words(&mel_args("polyCube", &[], &[kw("width", Arg::Int(2)), kw("ch", Arg::Bool(false))])), "-width 2 -ch 0");
        // positionals come first, lists are flattened
        assert_eq!(words(&mel_args("select", &[Arg::List(vec![s("a"), s("b")])], &[kw("add", Arg::Bool(true))])), "a b -add");
        // an arity-3 flag takes a tuple; a list of tuples repeats the flag
        assert_eq!(words(&mel_args("xform", &[s("a")], &[kw("t", Arg::List(vec![Arg::Int(1), Arg::Int(2), Arg::Int(3)]))])), "a -t 1 2 3");
        let pts = Arg::List(vec![Arg::List(vec![Arg::Int(0), Arg::Int(0), Arg::Int(0)]), Arg::List(vec![Arg::Int(1), Arg::Int(0), Arg::Int(0)])]);
        assert_eq!(words(&mel_args("curve", &[], &[kw("d", Arg::Int(1)), kw("p", pts)])), "-d 1 -p 0 0 0 -p 1 0 0");
        // a multi-use one-value flag repeats
        assert_eq!(words(&mel_args("ls", &[], &[kw("type", Arg::List(vec![s("mesh"), s("joint")]))])), "-type mesh -type joint");
        // query mode: value flags set to True are bare
        assert_eq!(words(&mel_args("xform", &[s("a")], &[kw("q", Arg::Bool(true)), kw("t", Arg::Bool(true)), kw("ws", Arg::Bool(true))])), "a -q -t -ws");
        // None is left out
        assert_eq!(words(&mel_args("polyCube", &[], &[kw("n", Arg::None)])), "");
    }

    /// The mapped arguments run through the interpreter like the MEL they stand for.
    #[test]
    fn mapped_args_match_mel() {
        let run = |cmd: &str, pos: &[Arg], kw: &[(String, Arg)], s: &mut Scene, i: &mut Interp| i.call_cmd(s, &mut NoHost, cmd, mel_args(cmd, pos, kw));
        let mut sc = Scene::new();
        let mut i = Interp::new();
        let r = run("polyCube", &[], &[kw("width", Arg::Int(2)), kw("sy", Arg::Int(3)), kw("n", s("box"))], &mut sc, &mut i).unwrap();
        assert_eq!(r.list().first().map(|v| v.str()).as_deref(), Some("box"));
        assert_eq!(i.run(&mut sc, &mut NoHost, "getAttr polyCube1.width").unwrap().num(), 2.0);
        assert_eq!(i.run(&mut sc, &mut NoHost, "getAttr polyCube1.subdivisionsHeight").unwrap().num(), 3.0);
        run("move", &[Arg::Int(1), Arg::Int(2), Arg::Int(3), s("box")], &[kw("r", Arg::Bool(true))], &mut sc, &mut i).unwrap();
        let t = run("xform", &[s("box")], &[kw("q", Arg::Bool(true)), kw("t", Arg::Bool(true)), kw("ws", Arg::Bool(true))], &mut sc, &mut i).unwrap();
        assert_eq!(t.list().iter().map(|v| v.num()).collect::<Vec<_>>(), vec![1.0, 2.0, 3.0]);
        // q=True works wherever it is written, and the query leaves the box where it is
        let t = run("xform", &[s("box")], &[kw("ws", Arg::Bool(true)), kw("t", Arg::Bool(true)), kw("q", Arg::Bool(true))], &mut sc, &mut i).unwrap();
        assert_eq!(t.list().iter().map(|v| v.num()).collect::<Vec<_>>(), vec![1.0, 2.0, 3.0]);
        assert_eq!(i.run(&mut sc, &mut NoHost, "getAttr box.ty").unwrap().num(), 2.0);
        // a presence-only flag set to False is off: the layer gets the selected box
        run("select", &[s("box")], &[], &mut sc, &mut i).unwrap();
        run("createDisplayLayer", &[], &[kw("n", s("full")), kw("empty", Arg::Bool(false))], &mut sc, &mut i).unwrap();
        let id = sc.find("box").unwrap();
        assert!(sc.node(&id).unwrap().layer.is_some());
        let p = run("imagePlane", &[], &[kw("camera", s("persp")), kw("width", Arg::Int(4)), kw("maintainRatio", Arg::Bool(false)), kw("name", s("ref"))], &mut sc, &mut i).unwrap();
        assert_eq!(p.str(), "ref");
    }
}
