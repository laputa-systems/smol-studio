//! Lossless host-config edits, with semantic checks before publication.
mod registration;
pub(super) use registration::{register, remove};
use rowan::ast::AstNode;
use std::{collections::HashMap, str::FromStr};
use yaml_edit::anchor_resolution::AnchorRegistry;
use yaml_edit::{Alias, ScalarStyle, ScalarType, ScalarValue, SyntaxKind, YamlFile, YamlValue};
use zeroize::Zeroizing;

const INVALID: &str = "Kubeconfig contains invalid or unsupported YAML; the file was preserved.";
type Node = rowan::SyntaxNode<yaml_edit::Lang>;

pub(super) fn parse(text: &str) -> Result<(YamlFile, YamlValue), String> {
    // Bound parser nesting before constructing a recursive tree. These limits
    // exceed ordinary kubeconfigs without allowing pathological local files to
    // overflow a worker stack or expand aliases without a bound.
    let tokens = yaml_edit::lex(text);
    let mut flow_depth = 0usize;
    let mut aliases = 0usize;
    let mut line_sequences = 0usize;
    for (kind, value) in &tokens {
        match kind {
            SyntaxKind::LEFT_BRACE | SyntaxKind::LEFT_BRACKET => flow_depth += 1,
            SyntaxKind::RIGHT_BRACE | SyntaxKind::RIGHT_BRACKET => {
                flow_depth = flow_depth.saturating_sub(1)
            }
            SyntaxKind::INDENT if value.len() > 128 => return Err(INVALID.into()),
            SyntaxKind::REFERENCE => aliases += 1,
            SyntaxKind::DASH => line_sequences += 1,
            SyntaxKind::NEWLINE => line_sequences = 0,
            _ => {}
        }
        if flow_depth > 64 || aliases > 1024 || line_sequences > 64 {
            return Err(INVALID.into());
        }
    }
    let file = YamlFile::from_str(text).map_err(|_| INVALID)?;
    if file.documents().count() > 1 {
        return Err(INVALID.into());
    }
    let Some(doc) = file.document() else {
        return Ok((file, YamlValue::Mapping(Default::default())));
    };
    let registry = AnchorRegistry::from_document(&doc);
    let nodes: HashMap<_, _> = doc
        .syntax()
        .descendants()
        .map(|node| {
            (
                (
                    u32::from(node.text_range().start()),
                    u32::from(node.text_range().end()),
                ),
                node,
            )
        })
        .collect();
    let mut budget = 4 * super::file::LIMIT;
    fn visit(
        node: &Node,
        registry: &AnchorRegistry,
        nodes: &HashMap<(u32, u32), Node>,
        depth: usize,
        budget: &mut usize,
    ) -> Result<(), String> {
        let cost = if node.kind() == SyntaxKind::SCALAR {
            usize::from(node.text_range().len()).saturating_add(32)
        } else {
            32
        };
        if depth > 128 || *budget < cost {
            return Err(INVALID.into());
        }
        *budget -= cost;
        if let Some(alias) = Alias::cast(node.clone()) {
            let value = registry.resolve_alias(&alias).map_err(|_| INVALID)?;
            let range = value.byte_range();
            let target = nodes.get(&(range.start, range.end)).ok_or(INVALID)?;
            visit(target, registry, nodes, depth + 1, budget)?;
        } else {
            for child in node.children() {
                visit(&child, registry, nodes, depth + 1, budget)?;
            }
        }
        Ok(())
    }
    visit(doc.syntax(), &registry, &nodes, 0, &mut budget)?;
    let mut value = YamlValue::from_document(&doc).map_err(|_| INVALID)?;
    standard_tags(&mut value);
    if matches!(&value, YamlValue::Scalar(s) if s.scalar_type() == ScalarType::Null) {
        return Ok((file, YamlValue::Mapping(Default::default())));
    }
    if value.as_mapping().is_none() {
        return Err(INVALID.into());
    }
    Ok((file, value))
}

fn standard_tags(value: &mut YamlValue) {
    // Explicit standard tags have the same meaning as implicit collection tags;
    // keep their CST spelling while comparing resolved kubeconfig values.
    if let YamlValue::Tagged(tag, inner) = value
        && ((tag == "!!seq" && matches!(**inner, YamlValue::Sequence(_)))
            || (tag == "!!map" && matches!(**inner, YamlValue::Mapping(_))))
    {
        *value = std::mem::replace(inner.as_mut(), YamlValue::mapping());
    }
    match value {
        YamlValue::Mapping(values) => values.values_mut().for_each(standard_tags),
        YamlValue::Sequence(values) => values.iter_mut().for_each(standard_tags),
        YamlValue::Tagged(_, inner) => standard_tags(inner),
        _ => {}
    }
}

pub(super) fn string(value: Option<&YamlValue>) -> Result<&str, String> {
    match value {
        None => Ok(""),
        Some(YamlValue::Scalar(s)) if s.scalar_type() == ScalarType::Null => Ok(""),
        Some(YamlValue::Scalar(s)) if s.scalar_type() == ScalarType::String => {
            if s.style() == ScalarStyle::Plain
                && s.tag().is_none()
                && matches!(
                    s.value(),
                    "y" | "Y"
                        | "yes"
                        | "Yes"
                        | "YES"
                        | "n"
                        | "N"
                        | "no"
                        | "No"
                        | "NO"
                        | "on"
                        | "On"
                        | "ON"
                        | "off"
                        | "Off"
                        | "OFF"
                )
            {
                return Err(
                    "Kubeconfig names that YAML interprets as booleans must be quoted.".into(),
                );
            }
            Ok(s.value())
        }
        _ => {
            Err("Kubeconfig has a non-string name or context field; the file was preserved.".into())
        }
    }
}

// Scalar presentation is intentionally ignored: substituting a quoted string
// for an alias preserves its value, even if its original used a block scalar.
pub(super) fn normalize(value: &mut YamlValue) {
    match value {
        YamlValue::Scalar(s)
            if s.scalar_type() == ScalarType::String && matches!(s.tag(), None | Some("!!str")) =>
        {
            *s = ScalarValue::string(s.value());
        }
        YamlValue::Mapping(map) => map.values_mut().for_each(normalize),
        YamlValue::Sequence(items) => items.iter_mut().for_each(normalize),
        YamlValue::Tagged(_, value) => normalize(value),
        _ => {}
    }
}

pub(super) fn select(text: &str, name: &str) -> Result<Zeroizing<String>, String> {
    let (file, mut expected) = parse(text)?;
    let mut detached = Zeroizing::new(text.to_owned());
    if let Some(doc) = file.document()
        && let Some(current) = doc.get("current-context")
    {
        let registry = AnchorRegistry::from_document(&doc);
        let current_range = current.byte_range();
        let resolved_range = if let Some(alias) = current.as_alias() {
            registry
                .resolve_alias(alias)
                .map_err(|_| INVALID)?
                .byte_range()
        } else {
            current_range
        };
        let old = string(expected.as_mapping().unwrap().get("current-context"))?;
        let quoted = serde_json::to_string(old).map_err(|_| INVALID)?;
        let mut changes = Vec::new();
        // Only detach aliases that resolve to this value, respecting anchor
        // redefinitions and aliases used as mapping keys or inside sequences.
        for alias in doc.syntax().descendants().filter_map(Alias::cast) {
            let resolved = registry.resolve_alias(&alias).map_err(|_| INVALID)?;
            if resolved.byte_range() == resolved_range {
                let range = alias.syntax().text_range();
                changes.push((
                    usize::from(range.start())..usize::from(range.end()),
                    quoted.clone(),
                ));
            }
        }
        // Find the enclosing VALUE, including anchor tokens outside the scalar.
        let node = doc
            .syntax()
            .descendants()
            .find(|node| {
                u32::from(node.text_range().start()) == current_range.start
                    && u32::from(node.text_range().end()) == current_range.end
            })
            .ok_or(INVALID)?;
        if let Some(value) = node.ancestors().find(|n| n.kind() == SyntaxKind::VALUE) {
            for token in value
                .descendants_with_tokens()
                .filter_map(|v| v.into_token())
            {
                if token.kind() == SyntaxKind::ANCHOR {
                    let range = token.text_range();
                    changes.push((
                        usize::from(range.start())..usize::from(range.end()),
                        String::new(),
                    ));
                }
            }
        }
        changes.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
        for (range, replacement) in changes {
            detached.replace_range(range, &replacement);
        }
    }
    let (editable, _) = parse(&detached)?;
    if !editable.set(
        "current-context",
        YamlValue::scalar(ScalarValue::double_quoted(name)),
    ) {
        return Err(INVALID.into());
    }
    let result = Zeroizing::new(editable.to_string());
    let (_, mut actual) = parse(&result)?;
    expected.as_mapping_mut().unwrap().insert(
        "current-context".into(),
        YamlValue::scalar(ScalarValue::string(name)),
    );
    normalize(&mut expected);
    normalize(&mut actual);
    if actual != expected {
        return Err(
            "The context edit would change unrelated kubeconfig data; the file was preserved."
                .into(),
        );
    }
    Ok(result)
}
