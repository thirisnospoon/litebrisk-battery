//! Which crates may depend on which (docs/architecture.md).
//!
//! - Library crates never reach GPUI or the app binary, so the logic is testable without a UI.
//!   The two programs with windows, the app and the setup, are the exceptions.
//! - `domain` depends on nothing in the workspace.
//! - Only `platform` uses the Windows API directly; everything `unsafe` stays there.

use crate::metadata::Graph;
use crate::{APP, Failure};

const TOOLS: &str = "xtask";
/// The installer, a second program with a window (docs/adr/0009-installer.md).
const SETUP: &str = "setup";
const WINDOWS_API: [&str; 2] = ["windows", "windows-sys"];

pub(crate) fn run(args: &[String]) -> Result<(), Failure> {
    if let Some(extra) = args.first() {
        return Err(Failure::Usage(format!(
            "layers takes no arguments, got `{extra}`"
        )));
    }
    let graph = Graph::load()?;
    let broken = check(&graph);
    if broken.is_empty() {
        println!("layers: ok");
        Ok(())
    } else {
        Err(Failure::Check(format!(
            "layers: {} rule(s) broken\n  {}",
            broken.len(),
            broken.join("\n  ")
        )))
    }
}

fn check(graph: &Graph) -> Vec<String> {
    let mut broken = Vec::new();
    for (id, package) in graph.packages.iter().filter(|(_, p)| p.workspace_member) {
        let name = package.name.as_str();
        let reach = graph.reachable(id);
        let reaches = |target: &str| {
            reach
                .iter()
                .any(|d| graph.packages.get(d).is_some_and(|p| p.name == target))
        };

        if name != APP && name != SETUP && name != TOOLS {
            for forbidden in ["gpui", APP, SETUP] {
                if reaches(forbidden) {
                    broken.push(format!(
                        "{name} depends on {forbidden}; only {APP} and {SETUP} may"
                    ));
                }
            }
        }
        if name == "domain" {
            for dep in &reach {
                if let Some(p) = graph.packages.get(dep).filter(|p| p.workspace_member) {
                    broken.push(format!(
                        "domain depends on {}; it must not depend on workspace crates",
                        p.name
                    ));
                }
            }
        }
        if name != "platform" {
            let direct = graph.normal_deps.get(id).into_iter().flatten();
            for dep in direct.filter_map(|d| graph.packages.get(d)) {
                if WINDOWS_API.contains(&dep.name.as_str()) {
                    broken.push(format!(
                        "{name} uses {} directly; Windows API calls belong in platform",
                        dep.name
                    ));
                }
            }
        }
    }
    broken
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::PathBuf;

    use super::*;
    use crate::metadata::Package;

    /// A graph of `(name, member, normal dependencies)`.
    fn graph(spec: &[(&str, bool, &[&str])]) -> Graph {
        let mut packages = BTreeMap::new();
        let mut normal_deps = BTreeMap::new();
        for (name, member, deps) in spec {
            packages.insert(
                name.to_string(),
                Package {
                    name: name.to_string(),
                    version: "1.0.0".into(),
                    license: None,
                    repository: None,
                    manifest_dir: PathBuf::new(),
                    proc_macro: false,
                    workspace_member: *member,
                },
            );
            normal_deps.insert(
                name.to_string(),
                deps.iter().map(|d| d.to_string()).collect::<BTreeSet<_>>(),
            );
        }
        Graph {
            packages,
            normal_deps,
        }
    }

    #[test]
    fn the_intended_layout_passes() {
        let g = graph(&[
            (APP, true, &["gpui", "platform", "domain"]),
            ("platform", true, &["windows"]),
            ("domain", true, &["serde"]),
            ("gpui", false, &["windows"]),
            ("windows", false, &[]),
            ("serde", false, &[]),
        ]);
        assert!(check(&g).is_empty());
    }

    #[test]
    fn a_library_reaching_gpui_is_reported_even_through_another_crate() {
        let g = graph(&[
            ("runtime", true, &["helper"]),
            ("helper", false, &["gpui"]),
            ("gpui", false, &[]),
        ]);
        assert_eq!(
            check(&g),
            ["runtime depends on gpui; only litebrisk-battery and setup may"]
        );
    }

    #[test]
    fn domain_may_not_use_workspace_crates() {
        let g = graph(&[("domain", true, &["platform"]), ("platform", true, &[])]);
        assert_eq!(
            check(&g),
            ["domain depends on platform; it must not depend on workspace crates"]
        );
    }

    #[test]
    fn only_platform_calls_the_windows_api() {
        let g = graph(&[
            ("store", true, &["windows-sys"]),
            ("windows-sys", false, &[]),
        ]);
        assert_eq!(
            check(&g),
            ["store uses windows-sys directly; Windows API calls belong in platform"]
        );
    }
}
