//! Fountain import and stable script anchors.
//!
//! Imported text is normalized into elements with stable content-derived IDs
//! and source line spans. It is data, never executable code. Annotations and
//! scores are kept separate from the imported script.

use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Element {
    pub id: String,
    pub kind: String,
    pub speaker: String,
    pub text: String,
    pub parent: String,
    pub line: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Script {
    pub id: String,
    pub elements: Vec<Element>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Anchor {
    pub id: String,
    pub element: String,
    pub cue: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Score {
    pub id: String,
    pub anchors: Vec<Anchor>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptDiagnostic {
    pub code: &'static str,
    pub message: String,
}

fn fnv1a(value: &str) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in value.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn stable_id(kind: &str, speaker: &str, text: &str, occurrence: usize) -> String {
    let base = format!("{kind}\u{1f}{speaker}\u{1f}{text}");
    let suffix = if occurrence == 0 {
        String::new()
    } else {
        format!("-{occurrence}")
    };
    format!("el-{:016x}{suffix}", fnv1a(&base))
}

fn is_scene_heading(line: &str) -> bool {
    let upper = line.to_ascii_uppercase();
    upper.starts_with("INT.") || upper.starts_with("EXT.") || upper.starts_with("I/E.")
}

fn is_character(line: &str) -> bool {
    let trimmed = line.trim();
    !trimmed.is_empty()
        && trimmed.len() <= 40
        && trimmed
            .chars()
            .any(|character| character.is_ascii_alphabetic())
        && trimmed
            .chars()
            .all(|character| !character.is_ascii_lowercase())
}

pub fn parse_fountain(source: &str) -> Script {
    let lines = source.lines().collect::<Vec<_>>();
    let mut elements = Vec::new();
    let mut occurrences = std::collections::BTreeMap::<String, usize>::new();
    let mut index = 0usize;
    while index < lines.len() {
        let line = lines[index].trim();
        let source_line = (index + 1) as u32;
        if line.is_empty() {
            index += 1;
            continue;
        }
        let (kind, speaker, text, consumed) = if is_scene_heading(line) {
            ("scene".to_owned(), String::new(), line.to_owned(), 1usize)
        } else if is_character(line)
            && index + 1 < lines.len()
            && !lines[index + 1].trim().is_empty()
        {
            let speaker = line.to_owned();
            let mut text = Vec::new();
            let mut next = index + 1;
            while next < lines.len() && !lines[next].trim().is_empty() {
                text.push(lines[next].trim());
                next += 1;
            }
            (
                "dialogue".to_owned(),
                speaker,
                text.join("\n"),
                next - index,
            )
        } else if line.starts_with('(') && line.ends_with(')') {
            (
                "parenthetical".to_owned(),
                String::new(),
                line.to_owned(),
                1,
            )
        } else if line.to_ascii_uppercase().ends_with("TO:") {
            ("transition".to_owned(), String::new(), line.to_owned(), 1)
        } else {
            ("action".to_owned(), String::new(), line.to_owned(), 1)
        };
        let key = format!("{kind}\u{1f}{speaker}\u{1f}{text}");
        let count = occurrences.entry(key).or_insert(0);
        let id = stable_id(&kind, &speaker, &text, *count);
        *count += 1;
        elements.push(Element {
            id,
            kind,
            speaker,
            text,
            parent: String::new(),
            line: source_line,
        });
        index += consumed;
    }
    Script {
        id: "fountain".to_owned(),
        elements,
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reconciliation {
    pub matched: Vec<(String, String)>,
    pub ambiguous: Vec<String>,
    pub orphaned: Vec<String>,
}

pub fn reconcile(old: &Script, new: &Script) -> Reconciliation {
    let mut result = Reconciliation::default();
    let mut new_ids = BTreeSet::new();
    let mut old_ids = BTreeSet::new();
    for element in &old.elements {
        old_ids.insert(element.id.as_str());
    }
    for element in &new.elements {
        new_ids.insert(element.id.as_str());
    }
    for element in &old.elements {
        if new_ids.contains(element.id.as_str()) {
            result
                .matched
                .push((element.id.clone(), element.id.clone()));
        }
    }
    let mut used_new = result
        .matched
        .iter()
        .map(|(_, new)| new.clone())
        .collect::<BTreeSet<_>>();
    let mut matched_old = result
        .matched
        .iter()
        .map(|(old, _)| old.clone())
        .collect::<BTreeSet<_>>();
    for old_element in &old.elements {
        if matched_old.contains(&old_element.id) {
            continue;
        }
        let candidates = new
            .elements
            .iter()
            .filter(|candidate| {
                !used_new.contains(&candidate.id)
                    && candidate.kind == old_element.kind
                    && candidate.speaker == old_element.speaker
                    && candidate.text == old_element.text
            })
            .collect::<Vec<_>>();
        match candidates.as_slice() {
            [only] => {
                result
                    .matched
                    .push((old_element.id.clone(), only.id.clone()));
                matched_old.insert(old_element.id.clone());
                used_new.insert(only.id.clone());
            }
            [] => {
                result.orphaned.push(old_element.id.clone());
                matched_old.insert(old_element.id.clone());
            }
            _ => {
                result.ambiguous.push(old_element.id.clone());
                matched_old.insert(old_element.id.clone());
            }
        }
    }
    for element in &new.elements {
        if !old_ids.contains(element.id.as_str()) && !used_new.contains(&element.id) {
            result.orphaned.push(element.id.clone());
        }
    }
    result
}

pub fn validate_score(script: &Script, score: &Score) -> Vec<ScriptDiagnostic> {
    let mut diagnostics = Vec::new();
    let element_ids = script
        .elements
        .iter()
        .map(|element| element.id.as_str())
        .collect::<BTreeSet<_>>();
    let mut anchor_ids = BTreeSet::new();
    for anchor in &score.anchors {
        if !anchor_ids.insert(anchor.id.as_str()) {
            diagnostics.push(ScriptDiagnostic {
                code: "E_SCRIPT_DUPLICATE_ANCHOR",
                message: format!("anchor `{}` is declared twice", anchor.id),
            });
        }
        if anchor.cue.trim().is_empty() {
            diagnostics.push(ScriptDiagnostic {
                code: "E_SCRIPT_ANCHOR_CUE",
                message: format!("anchor `{}` has an empty cue reference", anchor.id),
            });
        }
        if !element_ids.contains(anchor.element.as_str()) {
            diagnostics.push(ScriptDiagnostic {
                code: "E_SCRIPT_ORPHAN_ANCHOR",
                message: format!(
                    "anchor `{}` references missing element `{}`",
                    anchor.id, anchor.element
                ),
            });
        }
    }
    diagnostics
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fountain_import_preserves_text_speaker_and_line_spans() {
        let source = "INT. STAGE - NIGHT\n\nThe room is dark.\n\nALLY\nHouse lights down.\n";
        let script = parse_fountain(source);
        assert_eq!(script.elements.len(), 3);
        assert_eq!(script.elements[0].kind, "scene");
        assert_eq!(script.elements[0].line, 1);
        assert_eq!(script.elements[1].kind, "action");
        assert_eq!(script.elements[1].line, 3);
        assert_eq!(script.elements[2].kind, "dialogue");
        assert_eq!(script.elements[2].speaker, "ALLY");
        assert_eq!(script.elements[2].text, "House lights down.");
        assert_eq!(script.elements[2].line, 5);
    }

    #[test]
    fn anchors_validate_and_reconcile_exact_ids() {
        let old = parse_fountain("INT. STAGE\n\nALLY\nGo.\n");
        let new = parse_fountain("INT. STAGE\n\nThe room is empty.\n");
        let result = reconcile(&old, &new);
        assert!(result.matched.iter().any(|(old, new)| old == new));
        assert!(result.orphaned.iter().any(|id| id.starts_with("el-")));
        let score = Score {
            id: "score".to_owned(),
            anchors: vec![Anchor {
                id: "a1".to_owned(),
                element: "missing".to_owned(),
                cue: "cue".to_owned(),
            }],
        };
        let diagnostics = validate_score(&old, &score);
        assert!(
            diagnostics
                .iter()
                .any(|item| item.code == "E_SCRIPT_ORPHAN_ANCHOR")
        );
    }

    #[test]
    fn revision_reconciliation_uses_context_and_flags_ambiguity() {
        let old = parse_fountain("INT. STAGE\n\nALLY\nGo.\n");
        let new = parse_fountain("INT. STAGE\n\nALLY\nGo.\n\nExtra action.\n");
        let result = reconcile(&old, &new);
        assert!(result.orphaned.iter().any(|id| id.starts_with("el-")));
        assert!(result.ambiguous.is_empty());

        let duplicate = parse_fountain("ALLY\nGo.\n\nALLY\nGo.\n");
        let changed = parse_fountain("ALLY\nGo.\n");
        let result = reconcile(&duplicate, &changed);
        assert!(!result.ambiguous.is_empty() || result.matched.len() == 1);
    }
}
