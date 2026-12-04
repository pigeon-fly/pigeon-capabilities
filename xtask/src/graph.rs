//! `cargo xtask graph`: the crates, their layers and edges; a layer breach or a cycle fails.

use std::collections::BTreeMap;
use std::path::Path;

use pigeon_kit_declare::{Names, dependency_problem, names_for_path};
use pigeon_kit_problem::Problems;

use crate::problem;
use crate::workspace;

pub fn run(root: &Path, dot: bool) -> Result<Problems, Problems> {
    let ws = workspace::load(root)?;
    let mut out = Problems::new();
    let mut nodes: BTreeMap<String, Names> = BTreeMap::new();
    for c in ws.crates.iter().filter(|c| !c.is_xtask()) {
        match names_for_path(&c.rel) {
            Ok(n) => {
                nodes.insert(c.name().to_owned(), n);
            }
            Err(p) => out.extend(p),
        }
    }
    let mut edges: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for c in ws.crates.iter().filter(|c| !c.is_xtask()) {
        let mut to: Vec<String> = c
            .linked()
            .filter(|d| nodes.contains_key(&d.name))
            .map(|d| d.name.clone())
            .collect();
        to.sort();
        to.dedup();
        if let Some(from) = nodes.get(c.name()) {
            for t in &to {
                if let Some(p) = nodes.get(t).and_then(|n| dependency_problem(from, n)) {
                    out.push(p);
                }
            }
        }
        edges.insert(c.name().to_owned(), to);
    }
    out.extend(cycles(&edges));
    if dot {
        println!("digraph crates {{\n  rankdir=BT;");
        for (name, n) in &nodes {
            println!(
                "  \"{name}\" [label=\"{}\\nlayer {}\"];",
                n.component,
                n.layer()
            );
        }
        for (from, to) in &edges {
            for t in to {
                println!("  \"{from}\" -> \"{t}\";");
            }
        }
        println!("}}");
    } else {
        for (name, n) in &nodes {
            let to = edges.get(name).cloned().unwrap_or_default();
            println!(
                "{} {name} ({}, {:?}) -> {}",
                n.layer(),
                n.component,
                n.role,
                if to.is_empty() {
                    "-".into()
                } else {
                    to.join(", ")
                }
            );
        }
    }
    Ok(out)
}

/// Every cycle, once each, as a problem naming its crates.
pub fn cycles(edges: &BTreeMap<String, Vec<String>>) -> Problems {
    #[derive(Clone, Copy, PartialEq)]
    enum Mark {
        New,
        Open,
        Done,
    }
    fn visit(
        n: &str,
        edges: &BTreeMap<String, Vec<String>>,
        marks: &mut BTreeMap<String, Mark>,
        stack: &mut Vec<String>,
        out: &mut Problems,
    ) {
        marks.insert(n.to_owned(), Mark::Open);
        stack.push(n.to_owned());
        for t in edges.get(n).into_iter().flatten() {
            match marks.get(t).copied().unwrap_or(Mark::New) {
                Mark::New => visit(t, edges, marks, stack, out),
                Mark::Open => {
                    let at = stack.iter().position(|s| s == t).unwrap_or(0);
                    let mut ring = stack[at..].to_vec();
                    ring.push(t.clone());
                    out.push(problem(
                        "xtask.cycle",
                        format!("a dependency cycle: {}", ring.join(" -> ")),
                    ));
                }
                Mark::Done => {}
            }
        }
        stack.pop();
        marks.insert(n.to_owned(), Mark::Done);
    }
    let mut marks = BTreeMap::new();
    let mut out = Problems::new();
    for n in edges.keys() {
        if marks.get(n).copied().unwrap_or(Mark::New) == Mark::New {
            visit(n, edges, &mut marks, &mut Vec::new(), &mut out);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_cycles() {
        let e = |pairs: &[(&str, &[&str])]| {
            pairs
                .iter()
                .map(|(a, b)| ((*a).to_owned(), b.iter().map(|s| (*s).to_owned()).collect()))
                .collect::<BTreeMap<_, _>>()
        };
        assert!(cycles(&e(&[("a", &["b"]), ("b", &["c"]), ("c", &[])])).is_empty());
        let found = cycles(&e(&[("a", &["b"]), ("b", &["c"]), ("c", &["a"])]));
        assert_eq!(found.len(), 1);
        assert!(found.to_string().contains("a -> b -> c -> a"));
    }
}
