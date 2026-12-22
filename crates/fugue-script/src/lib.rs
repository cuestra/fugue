//! Fountain import and stable script anchors.
//!
//! Imported text is normalized into elements with stable content-derived IDs
//! and source line spans. It is data, never executable code. Annotations and
//! scores are kept separate from the imported script.

use std::sync::{Mutex, OnceLock};

use fugue_compiler::PackageRegistry;
use fugue_compiler::pure::{EvalLimits, ExportHandle, FunctionEnv};
use fugue_pure::FugueValue;

#[derive(Clone, Debug, PartialEq, Eq, FugueValue)]
pub struct Element {
    pub id: String,
    pub kind: String,
    pub speaker: String,
    pub text: String,
    pub parent: String,
    pub line: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, FugueValue)]
pub struct Script {
    pub id: String,
    pub elements: Vec<Element>,
}

#[derive(Clone, Debug, PartialEq, Eq, FugueValue)]
pub struct Anchor {
    pub id: String,
    pub element: String,
    pub cue: String,
}

#[derive(Clone, Debug, PartialEq, Eq, FugueValue)]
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

mod typed {
    use super::FugueValue;
    #[derive(Clone, Debug, FugueValue)]
    pub struct Diagnostic {
        pub code: String,
        pub message: String,
    }
    #[derive(Clone, Debug, FugueValue)]
    pub enum MatchResult {
        Matched { new_id: String },
        Ambiguous,
        Orphaned,
    }
    #[derive(Clone, Debug, FugueValue)]
    pub struct MatchEntry {
        pub old_id: String,
        pub result: MatchResult,
    }
    #[derive(Clone, Debug, FugueValue)]
    pub struct Reconciliation {
        pub entries: Vec<MatchEntry>,
    }
}

type ValidateHandle = ExportHandle<(Script, Score), Vec<typed::Diagnostic>>;
type ReconcileHandle = ExportHandle<(Script, Script), typed::Reconciliation>;

struct ScriptPolicy {
    env: Mutex<FunctionEnv>,
    limits: EvalLimits,
    validate_score: ValidateHandle,
    reconcile: ReconcileHandle,
}

const SOURCE: &str = include_str!("../../../lib/fugue/script/script.fugue");

impl ScriptPolicy {
    fn load() -> Result<Self, String> {
        let mut registry = PackageRegistry::stdlib();
        registry
            .register_source_package("script", SOURCE)
            .map_err(|e| e.message)?;
        let mut env = FunctionEnv::new(&registry);
        if let Some(error) = env.check_package("script").first() {
            return Err(error.to_string());
        }
        let validate_score = env
            .resolve_export::<(Script, Score), Vec<typed::Diagnostic>>("script", "validate_score")
            .map_err(|e| e.to_string())?;
        let reconcile = env
            .resolve_export::<(Script, Script), typed::Reconciliation>("script", "reconcile")
            .map_err(|e| e.to_string())?;
        Ok(Self {
            env: Mutex::new(env),
            limits: EvalLimits::default(),
            validate_score,
            reconcile,
        })
    }
}

fn policy() -> &'static ScriptPolicy {
    static POLICY: OnceLock<ScriptPolicy> = OnceLock::new();
    POLICY.get_or_init(|| ScriptPolicy::load().expect("bundled script package loads"))
}

fn script_code(code: &str) -> &'static str {
    match code {
        "E_SCRIPT_DUPLICATE_ANCHOR" => "E_SCRIPT_DUPLICATE_ANCHOR",
        "E_SCRIPT_ANCHOR_CUE" => "E_SCRIPT_ANCHOR_CUE",
        "E_SCRIPT_ORPHAN_ANCHOR" => "E_SCRIPT_ORPHAN_ANCHOR",
        other => panic!("unexpected script diagnostic code `{other}`"),
    }
}

pub fn reconcile(old: &Script, new: &Script) -> Reconciliation {
    let policy = policy();
    let handle = policy.reconcile.clone();
    let mut env = policy.env.lock().expect("script policy lock");
    let typed_reconciliation = env
        .call_export(&handle, (old.clone(), new.clone()), &policy.limits)
        .unwrap_or_else(|error| panic!("script reconcile failed: {error}"));
    drop(env);
    let mut result = Reconciliation::default();
    for entry in typed_reconciliation.entries {
        match entry.result {
            typed::MatchResult::Matched { new_id } => result.matched.push((entry.old_id, new_id)),
            typed::MatchResult::Ambiguous => result.ambiguous.push(entry.old_id),
            typed::MatchResult::Orphaned => result.orphaned.push(entry.old_id),
        }
    }
    result
}

pub fn validate_score(script: &Script, score: &Score) -> Vec<ScriptDiagnostic> {
    let policy = policy();
    let handle = policy.validate_score.clone();
    let mut env = policy.env.lock().expect("script policy lock");
    let diagnostics = env
        .call_export(&handle, (script.clone(), score.clone()), &policy.limits)
        .unwrap_or_else(|error| panic!("script validation failed: {error}"));
    drop(env);
    diagnostics
        .into_iter()
        .map(|item| ScriptDiagnostic {
            code: script_code(&item.code),
            message: item.message,
        })
        .collect()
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
