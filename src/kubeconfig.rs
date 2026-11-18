//! Host kubeconfig selection without invoking kubectl, auth plugins or a cluster.
//! Loading precedence and write destination follow client-go's PathOptions.
mod file;
mod managed;
mod private;
pub(crate) use managed::{refresh_cluster, remove_cluster, use_cluster};
mod yaml;
use file::{Locks, Source};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    path::PathBuf,
};
use yaml_edit::{ScalarType, YamlValue};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sources {
    paths: Vec<PathBuf>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Context {
    pub name: String,
    pub cluster: String,
    pub namespace: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub contexts: Vec<Context>,
    pub current: String,
    sources: Sources,
    revision: [u8; 32],
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    pub name: String,
    sources: Sources,
    revision: [u8; 32],
}
impl Snapshot {
    pub fn selection(&self, name: &str) -> Option<Selection> {
        self.contexts
            .iter()
            .any(|c| c.name == name)
            .then(|| Selection {
                name: name.into(),
                sources: self.sources.clone(),
                revision: self.revision,
            })
    }
    pub fn paths(&self) -> &[PathBuf] {
        &self.sources.paths
    }
}
impl Sources {
    pub fn host() -> Result<Self, String> {
        let home = directories::BaseDirs::new().ok_or("Cannot locate your home directory.")?;
        let cwd =
            std::env::current_dir().map_err(|_| "Cannot resolve relative kubeconfig paths.")?;
        Self::from_environment(
            std::env::var_os("KUBECONFIG").as_deref(),
            home.home_dir().join(".kube/config"),
            cwd,
        )
    }
    pub fn from_environment(
        value: Option<&OsStr>,
        default: PathBuf,
        cwd: PathBuf,
    ) -> Result<Self, String> {
        let mut paths = Vec::new();
        let inputs = value
            .filter(|v| !v.is_empty())
            .map(|v| std::env::split_paths(v).collect::<Vec<_>>())
            .unwrap_or_else(|| vec![default]);
        for path in inputs.into_iter().filter(|p| !p.as_os_str().is_empty()) {
            let path = if path.is_absolute() {
                path
            } else {
                cwd.join(path)
            };
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
        if paths.len() > 64 {
            return Err("Too many kubeconfig files; at most 64 can be loaded.".into());
        }
        Ok(Self { paths })
    }
    fn read(&self) -> Result<Vec<Source>, String> {
        self.paths
            .iter()
            .filter_map(|path| match Source::read(path) {
                Ok(Some(file)) => Some(Ok(file)),
                Ok(None) => None,
                Err(error) => Some(Err(error)),
            })
            .collect()
    }
    pub fn load(&self) -> Result<Snapshot, String> {
        self.snapshot(&self.read()?)
    }
    fn snapshot(&self, files: &[Source]) -> Result<Snapshot, String> {
        let mut contexts = BTreeMap::new();
        let mut current = String::new();
        let mut hash = Sha256::new();
        for path in &self.paths {
            hash.update(format!("{path:?}\0"));
        }
        for file in files {
            file.fingerprint(&mut hash);
            let (_, value) = yaml::parse(&file.text)?;
            let map = value.as_mapping().unwrap();
            let selected = yaml::string(map.get("current-context"))?;
            if current.is_empty() {
                current = selected.into();
            }
            for kind in ["contexts", "clusters", "users"] {
                let Some(items) = map.get(kind) else {
                    continue;
                };
                if matches!(items, YamlValue::Scalar(s) if s.scalar_type() == ScalarType::Null) {
                    continue;
                }
                let items = items
                    .as_sequence()
                    .ok_or("Kubeconfig entries must be lists.")?;
                let mut names = BTreeSet::new();
                for item in items {
                    let entry = item
                        .as_mapping()
                        .ok_or("Kubeconfig entries must be mappings.")?;
                    let name = yaml::string(entry.get("name"))?;
                    if !names.insert(name) {
                        return Err("Kubeconfig contains duplicate names in one file.".into());
                    }
                    if kind == "contexts" {
                        let context = entry
                            .get("context")
                            .and_then(YamlValue::as_mapping)
                            .ok_or("A kubeconfig context is invalid.")?;
                        let cluster = yaml::string(context.get("cluster"))?;
                        let namespace = yaml::string(context.get("namespace"))?;
                        yaml::string(context.get("user"))?;
                        if !name.is_empty() {
                            contexts.entry(name.to_owned()).or_insert_with(|| Context {
                                name: name.into(),
                                cluster: cluster.into(),
                                namespace: namespace.into(),
                            });
                        }
                    }
                }
            }
        }
        Ok(Snapshot {
            contexts: contexts.into_values().collect(),
            current,
            sources: self.clone(),
            revision: hash.finalize().into(),
        })
    }
    pub fn select(&self, selection: &Selection) -> Result<Snapshot, String> {
        const CHANGED: &str =
            "Kubeconfig changed since this context was listed. Refresh and select it again.";
        if self != &selection.sources {
            return Err(CHANGED.into());
        }
        let files = self.read()?;
        let before = self.snapshot(&files)?;
        if before.revision != selection.revision {
            return Err(CHANGED.into());
        }
        if before.selection(&selection.name).is_none() {
            return Err("That Kubernetes context no longer exists.".into());
        }
        if before.current == selection.name {
            return Ok(before);
        }
        let _locks = Locks::acquire(&self.paths, &files)?;
        // Client-go writes nonempty current-context into the first existing
        // file in loading precedence, even when the old value came later.
        let destination = files
            .first()
            .ok_or("No kubeconfig file contains that context.")?;
        let text = yaml::select(&destination.text, &selection.name)?;
        let stage = destination.stage(&text)?;
        if self.load()?.revision != before.revision {
            return Err(CHANGED.into());
        }
        destination.replace(stage)?;
        self.load()
    }
}

#[cfg(test)]
mod tests;
