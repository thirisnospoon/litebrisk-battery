//! The resolved dependency graph, from `cargo metadata`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::process::Command;

use serde_json::Value;

use crate::Failure;

#[derive(Debug)]
pub(crate) struct Package {
    pub(crate) name: String,
    pub(crate) version: String,
    pub(crate) license: Option<String>,
    pub(crate) repository: Option<String>,
    pub(crate) manifest_dir: PathBuf,
    pub(crate) proc_macro: bool,
    pub(crate) workspace_member: bool,
}

#[derive(Debug)]
pub(crate) struct Graph {
    pub(crate) packages: BTreeMap<String, Package>,
    /// Package id to the ids it depends on as normal (not build or dev) dependencies.
    pub(crate) normal_deps: BTreeMap<String, BTreeSet<String>>,
}

impl Graph {
    /// The graph for 64-bit Windows, the platform the app ships for.
    pub(crate) fn load() -> Result<Self, Failure> {
        let output = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
            .args(["metadata", "--format-version", "1", "--locked"])
            .args(["--filter-platform", "x86_64-pc-windows-msvc"])
            .current_dir(crate::root())
            .output()
            .map_err(|e| Failure::Broken(format!("cannot run cargo metadata: {e}")))?;
        if !output.status.success() {
            return Err(Failure::Broken(format!(
                "cargo metadata failed:\n{}",
                String::from_utf8_lossy(&output.stderr)
            )));
        }
        let json: Value = serde_json::from_slice(&output.stdout)
            .map_err(|e| Failure::Broken(format!("cargo metadata printed invalid JSON: {e}")))?;
        parse(&json)
            .ok_or_else(|| Failure::Broken("cargo metadata output has an unexpected shape".into()))
    }

    pub(crate) fn id_of(&self, name: &str) -> Option<&str> {
        self.packages
            .iter()
            .find(|(_, p)| p.name == name && p.workspace_member)
            .map(|(id, _)| id.as_str())
    }

    /// Every package `id` reaches through normal dependencies, `id` itself excluded.
    pub(crate) fn reachable(&self, id: &str) -> BTreeSet<String> {
        let mut seen = BTreeSet::new();
        let mut stack: Vec<&str> = vec![id];
        while let Some(current) = stack.pop() {
            for dep in self.normal_deps.get(current).into_iter().flatten() {
                if seen.insert(dep.clone()) {
                    stack.push(dep);
                }
            }
        }
        seen
    }
}

fn parse(json: &Value) -> Option<Graph> {
    let members: BTreeSet<&str> = json["workspace_members"]
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let mut packages = BTreeMap::new();
    for p in json["packages"].as_array()? {
        let id = p["id"].as_str()?;
        let manifest = PathBuf::from(p["manifest_path"].as_str()?);
        let proc_macro = p["targets"].as_array()?.iter().all(|t| {
            t["kind"]
                .as_array()
                .is_some_and(|k| k.iter().any(|k| k == "proc-macro"))
        });
        packages.insert(
            id.to_string(),
            Package {
                name: p["name"].as_str()?.to_string(),
                version: p["version"].as_str()?.to_string(),
                license: p["license"].as_str().map(str::to_string),
                repository: p["repository"].as_str().map(str::to_string),
                manifest_dir: manifest.parent()?.to_path_buf(),
                proc_macro,
                workspace_member: members.contains(id),
            },
        );
    }
    let mut normal_deps = BTreeMap::new();
    for node in json["resolve"]["nodes"].as_array()? {
        let id = node["id"].as_str()?.to_string();
        let mut deps = BTreeSet::new();
        for dep in node["deps"].as_array()? {
            let normal = dep["dep_kinds"]
                .as_array()?
                .iter()
                .any(|k| k["kind"].is_null());
            if normal {
                deps.insert(dep["pkg"].as_str()?.to_string());
            }
        }
        normal_deps.insert(id, deps);
    }
    Some(Graph {
        packages,
        normal_deps,
    })
}
