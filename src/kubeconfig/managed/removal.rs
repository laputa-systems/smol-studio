use super::*;
use std::collections::BTreeSet;

pub(crate) fn remove_cluster(
    runtime: &Runtime,
    name: &str,
    cancel: &AtomicBool,
) -> Result<Option<Snapshot>, String> {
    let Some(store) = Store::existing_host()? else {
        return Ok(None);
    };
    let identity = Identity::local(&store, runtime, name)?;
    remove(&Sources::host()?, &identity, cancel)
}

pub(super) fn remove(
    sources: &Sources,
    identity: &Identity,
    cancel: &AtomicBool,
) -> Result<Option<Snapshot>, String> {
    let files = sources.read()?;
    let reviewed = sources.snapshot(&files)?;
    let maps = files
        .iter()
        .map(|file| entries(std::slice::from_ref(file)))
        .collect::<Result<Vec<_>, _>>()?;
    let owned = |kind: &str, value: &YamlValue| body(value, kind).is_some_and(|b| identity.owns(b));
    if !maps
        .iter()
        .flat_map(|m| m.iter())
        .any(|((kind, _), v)| owned(kind, v))
    {
        return Ok(None);
    }
    // Keep a removed current-context name unresolved, as kubectl does: an empty
    // value could select a production context in the next KUBECONFIG file.
    let active_owned = maps
        .iter()
        .find_map(|m| m.get(&("contexts".into(), reviewed.current.clone())))
        .is_some_and(|v| owned("contexts", v));
    if active_owned
        && maps.iter().any(|m| {
            m.get(&("contexts".into(), reviewed.current.clone()))
                .is_some_and(|v| !owned("contexts", v))
        })
    {
        return Err("A different host context shadows the deleted cluster's active context; host configuration was preserved to avoid switching your next command to that context.".into());
    }
    let mut references = BTreeSet::new();
    for map in &maps {
        for ((kind, _), value) in map {
            if kind != "contexts" || owned(kind, value) {
                continue;
            }
            let context = body(value, kind)
                .and_then(YamlValue::as_mapping)
                .ok_or(INVALID)?;
            for (field, kind) in [("cluster", "clusters"), ("user", "users")] {
                references.insert((
                    kind.to_owned(),
                    yaml::string(context.get(field))?.to_owned(),
                ));
            }
        }
    }
    let _locks = Locks::acquire(&sources.paths, &files)?;
    let mut stages = Vec::new();
    for (file, map) in files.iter().zip(maps.iter()) {
        let removals = map
            .iter()
            .filter_map(|((kind, name), v)| {
                (owned(kind, v)
                    && (kind == "contexts" || !references.contains(&(kind.clone(), name.clone()))))
                .then_some((kind.clone(), name.clone()))
            })
            .collect::<BTreeSet<_>>();
        if !removals.is_empty() {
            let text = yaml::remove(&file.text, &removals)?;
            let stage = file.stage(&text)?;
            stages.push((file, text, stage));
        }
    }
    if sources.load()?.revision != reviewed.revision {
        return Err(CHANGED.into());
    }
    // Stage every file first; replace each atomically. If a later write fails,
    // report incomplete cleanup instead of rolling back over external edits.
    for (file, text, stage) in stages {
        if cancel.load(Ordering::Acquire) {
            return Err("Host context cleanup stopped; some managed entries may remain.".into());
        }
        let current = Source::read(&file.path)?.ok_or(CHANGED)?;
        // Directory aliases can reach a file we already replaced. Distinct
        // hard links still need their own replacement and retain the old text.
        if current.text == text {
            continue;
        }
        let mut before = Sha256::new();
        file.fingerprint(&mut before);
        let mut after = Sha256::new();
        current.fingerprint(&mut after);
        if before.finalize() != after.finalize() {
            return Err(CHANGED.into());
        }
        file.replace(stage)?;
    }
    sources.load().map(Some)
}
