use super::*;
use std::collections::{BTreeMap, BTreeSet};
use yaml_edit::{Mapping, Sequence, YamlNode};

fn sequence(node: YamlNode) -> Option<Sequence> {
    node.as_sequence()
        .cloned()
        .or_else(|| node.as_tagged().and_then(|t| t.as_sequence()))
}
fn mapping(node: YamlNode) -> Option<Mapping> {
    node.as_mapping()
        .cloned()
        .or_else(|| node.as_tagged().and_then(|t| t.as_mapping()))
}

// Expand at the original reference position (anchor names may be redefined).
// Flow form can replace an inline alias without consuming its trailing comment.
fn flow(node: YamlNode, registry: &AnchorRegistry) -> Result<YamlNode, String> {
    Ok(match node {
        YamlNode::Alias(alias) => flow(
            registry.resolve_alias(&alias).map_err(|_| INVALID)?,
            registry,
        )?,
        YamlNode::Mapping(mapping) => {
            let result = Mapping::new_flow();
            for (key, value) in mapping.iter() {
                result.set(flow(key, registry)?, flow(value, registry)?);
            }
            YamlNode::Mapping(result)
        }
        YamlNode::Sequence(sequence) => {
            let result = Sequence::new_flow();
            for value in sequence.values() {
                result.push(flow(value, registry)?);
            }
            YamlNode::Sequence(result)
        }
        YamlNode::TaggedNode(tagged)
            if tagged.as_mapping().is_some() || tagged.as_sequence().is_some() =>
        {
            let inner = if let Some(map) = tagged.as_mapping() {
                YamlNode::Mapping(map)
            } else {
                YamlNode::Sequence(tagged.as_sequence().ok_or(INVALID)?)
            };
            let text = format!(
                "value: {} {}",
                tagged.tag().ok_or(INVALID)?,
                flow(inner, registry)?
            );
            YamlFile::from_str(&text)
                .map_err(|_| INVALID)?
                .document()
                .and_then(|d| d.get("value"))
                .ok_or(INVALID)?
        }
        other => {
            let result = Sequence::new_flow();
            result.push(other);
            result.get(0).ok_or(INVALID)?
        }
    })
}

fn detach(text: &str) -> Result<Zeroizing<String>, String> {
    let (file, _) = parse(text)?;
    let Some(doc) = file.document() else {
        return Ok(Zeroizing::new(text.into()));
    };
    let registry = AnchorRegistry::from_document(&doc);
    let ranges: Vec<_> = ["contexts", "clusters", "users"]
        .into_iter()
        .filter_map(|kind| doc.get(kind).map(|n| n.byte_range()))
        .collect();
    let mut edits = Vec::new();
    for alias in doc.syntax().descendants().filter_map(Alias::cast) {
        let target = registry.resolve_alias(&alias).map_err(|_| INVALID)?;
        let r = target.byte_range();
        if ranges
            .iter()
            .any(|field| field.start <= r.start && r.end <= field.end)
        {
            let r = alias.syntax().text_range();
            edits.push((
                usize::from(r.start())..usize::from(r.end()),
                flow(target, &registry)?.to_string(),
            ));
        }
    }
    // List anchors can sit just outside the list itself, in its VALUE wrapper.
    for kind in ["contexts", "clusters", "users"] {
        if let Some(value) = doc.get(kind) {
            let r = value.byte_range();
            let node = doc
                .syntax()
                .descendants()
                .find(|n| {
                    u32::from(n.text_range().start()) == r.start
                        && u32::from(n.text_range().end()) == r.end
                })
                .ok_or(INVALID)?;
            let root = node
                .ancestors()
                .find(|n| n.kind() == SyntaxKind::VALUE)
                .unwrap_or(node);
            for token in root
                .descendants_with_tokens()
                .filter_map(|n| n.into_token())
            {
                if token.kind() == SyntaxKind::ANCHOR {
                    let r = token.text_range();
                    edits.push((usize::from(r.start())..usize::from(r.end()), String::new()));
                }
            }
        }
    }
    edits.sort_by_key(|(r, _)| std::cmp::Reverse(r.start));
    edits.dedup_by(|a, b| a.0 == b.0);
    let mut result = Zeroizing::new(text.to_owned());
    for (range, value) in edits {
        result.replace_range(range, &value);
    }
    Ok(result)
}

pub(in crate::kubeconfig) fn register(
    text: &str,
    updates: &BTreeMap<(String, String), YamlValue>,
    selected: Option<&str>,
) -> Result<Zeroizing<String>, String> {
    let (_, mut expected) = parse(text)?;
    let detached = detach(text)?;
    let (file, original) = parse(&detached)?;
    for ((kind, name), value) in updates {
        let before = original
            .as_mapping()
            .unwrap()
            .get(kind)
            .and_then(YamlValue::as_sequence);
        let index = before.and_then(|v| {
            v.iter().position(|item| {
                item.as_mapping()
                    .and_then(|m| m.get("name"))
                    .and_then(YamlValue::as_str)
                    == Some(name)
            })
        });
        let expected_list = expected
            .as_mapping_mut()
            .unwrap()
            .entry(kind.clone())
            .or_insert_with(YamlValue::sequence);
        if matches!(expected_list, YamlValue::Scalar(s) if s.scalar_type() == ScalarType::Null) {
            *expected_list = YamlValue::sequence();
        }
        let items = expected_list.as_sequence_mut().ok_or(INVALID)?;
        if let Some(index) = index {
            items[index] = value.clone();
        } else {
            items.push(value.clone());
        }
        let sequence = file
            .document()
            .and_then(|d| d.get(kind.as_str()))
            .and_then(sequence);
        if let Some(sequence) = sequence {
            if let Some(index) = index {
                if let Some(mapping) = sequence.get(index).and_then(mapping) {
                    patch(
                        &mapping,
                        before.unwrap()[index].as_mapping().ok_or(INVALID)?,
                        value.as_mapping().ok_or(INVALID)?,
                    );
                } else {
                    sequence.set(index, value);
                }
            } else {
                sequence.push(value);
            }
        } else if !file.set(kind.as_str(), expected_list.clone()) {
            return Err(INVALID.into());
        }
    }
    let mut result = Zeroizing::new(file.to_string());
    if let Some(name) = selected {
        result = select(&result, name)?;
        expected.as_mapping_mut().unwrap().insert(
            "current-context".into(),
            YamlValue::scalar(ScalarValue::string(name)),
        );
    }
    if result.len() > super::super::file::LIMIT {
        return Err("The updated kubeconfig exceeds the supported size; it was preserved.".into());
    }
    let (_, mut actual) = parse(&result)?;
    normalize(&mut expected);
    normalize(&mut actual);
    if expected != actual {
        return Err(
            "Registration would change unrelated kubeconfig data; the file was preserved.".into(),
        );
    }
    Ok(result)
}

pub(in crate::kubeconfig) fn remove(
    text: &str,
    names: &BTreeSet<(String, String)>,
) -> Result<Zeroizing<String>, String> {
    let (_, mut expected) = parse(text)?;
    let detached = detach(text)?;
    let (file, _) = parse(&detached)?;
    for kind in ["contexts", "clusters", "users"] {
        let Some(items) = expected
            .as_mapping_mut()
            .unwrap()
            .get_mut(kind)
            .and_then(YamlValue::as_sequence_mut)
        else {
            continue;
        };
        let indices = items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| {
                let name = item.as_mapping()?.get("name")?.as_str()?;
                names.contains(&(kind.into(), name.into())).then_some(index)
            })
            .collect::<Vec<_>>();
        if indices.is_empty() {
            continue;
        }
        let list = file.document().and_then(|d| d.get(kind)).and_then(sequence);
        for index in indices.into_iter().rev() {
            items.remove(index);
            if let Some(list) = &list {
                list.remove(index).ok_or(INVALID)?;
            }
        }
        if list.is_none() && !file.set(kind, YamlValue::from_sequence(items.clone())) {
            return Err(INVALID.into());
        }
    }
    let result = Zeroizing::new(file.to_string());
    if result.len() > super::super::file::LIMIT {
        return Err("The updated kubeconfig exceeds the supported size; it was preserved.".into());
    }
    let (_, mut actual) = parse(&result)?;
    normalize(&mut expected);
    normalize(&mut actual);
    if actual != expected {
        return Err(
            "Cleanup would change unrelated kubeconfig data; the file was preserved.".into(),
        );
    }
    Ok(result)
}

fn patch(
    mapping: &Mapping,
    before: &BTreeMap<String, YamlValue>,
    after: &BTreeMap<String, YamlValue>,
) {
    for key in before.keys().filter(|key| !after.contains_key(*key)) {
        mapping.remove(key.as_str());
    }
    for (key, value) in after {
        if before.get(key) == Some(value) {
            continue;
        }
        if let (Some(node), Some(old), Some(new)) = (
            mapping.get(key.as_str()).and_then(self::mapping),
            before.get(key).and_then(YamlValue::as_mapping),
            value.as_mapping(),
        ) {
            patch(&node, old, new);
        } else {
            mapping.set(key.as_str(), value);
        }
    }
}
