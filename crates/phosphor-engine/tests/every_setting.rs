//! Every saved value of a project, changed one at a time: it must still be there after save, close and open.

mod common;

use phosphor_engine::Composition;
use serde_json::Value;

/// The path of every value in `v`: list places as numbers.
fn leaves(v: &Value, at: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
    match v {
        Value::Object(o) => o.iter().for_each(|(k, x)| {
            at.push(k.clone());
            leaves(x, at, out);
            at.pop();
        }),
        Value::Array(a) => a.iter().enumerate().for_each(|(i, x)| {
            at.push(i.to_string());
            leaves(x, at, out);
            at.pop();
        }),
        Value::Null => {}
        _ => out.push(at.clone()),
    }
}

fn pointer(path: &[String]) -> String {
    path.iter().map(|p| format!("/{}", p.replace('~', "~0").replace('/', "~1"))).collect()
}

/// Another value of the same kind.
fn other(v: &Value) -> Option<Value> {
    Some(match v {
        Value::Bool(b) => Value::Bool(!b),
        Value::Number(n) if n.is_f64() => (((n.as_f64()? + 0.125) * 64.0).round() / 64.0).into(),
        Value::Number(n) => (n.as_u64()? ^ 1).into(),
        Value::String(s) => format!("{s}x").into(),
        _ => return None,
    })
}

#[test]
fn every_saved_setting_survives_save_and_open() {
    let base: Value = serde_json::from_str(&common::everything().to_json()).expect("json");
    let mut paths = Vec::new();
    leaves(&base, &mut Vec::new(), &mut paths);
    // (One of each kind of value is enough: the same path with other list places is the same code.)
    let mut seen = std::collections::HashSet::new();
    paths.retain(|p| seen.insert(p.iter().map(|k| if k.parse::<usize>().is_ok() { "#" } else { k }).collect::<Vec<_>>().join("/")));
    let (mut lost, mut checked) = (Vec::new(), 0);
    for p in &paths {
        let at = pointer(p);
        let name = p.iter().rev().find(|k| k.parse::<usize>().is_err()).cloned().unwrap_or_default();
        let mut changed = base.clone();
        let Some(new) = other(base.pointer(&at).expect("there")) else { continue };
        *changed.pointer_mut(&at).expect("there") = new.clone();
        // A word from a fixed list (an enum) doesn't open with another word: nothing to check.
        let Ok(comp) = serde_json::from_value::<Composition>(changed.clone()) else { continue };
        drop(comp);
        let opened = Composition::from_json(&changed.to_string()).expect("opens");
        let again: Value = serde_json::from_str(&opened.to_json()).expect("json");
        checked += 1;
        if again.pointer(&at) != Some(&new) {
            lost.push(format!("{at} ({name}): {new} became {:?}", again.pointer(&at)));
        }
    }
    eprintln!("{checked} settings checked, {} not kept", lost.len());
    eprintln!("{}", lost.join("\n"));
    // (Links between parts are put right on opening: a layer whose group or comp is gone, a slice or mask whose group is gone. on_curve = "made by an older version".)
    let mended = ["version", "saved_by", "look", "id", "comp", "parent", "group", "on_curve"];
    lost.retain(|l| !mended.iter().any(|a| l.contains(&format!("({a})"))));
    assert!(checked > 500, "only {checked}");
    assert!(lost.is_empty(), "lost through save and open:\n{}", lost.join("\n"));
}
