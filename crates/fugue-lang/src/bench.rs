//! Version-pinned FugueBench corpus and metric aggregation.
//!
//! The benchmark measures observable outcomes: compilation, hidden-test pass
//! rate, regressions, bounded repair iterations and latency. It does not treat
//! generated tests as proof of user intent or safety.

use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Task {
    pub id: String,
    pub category: String,
    pub prompt: String,
    pub initial: String,
    pub hidden_test: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Corpus {
    pub version: String,
    pub tasks: Vec<Task>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Metrics {
    pub first_pass_compile: bool,
    pub tests_passed: usize,
    pub tests_total: usize,
    pub regressions: usize,
    pub repair_iterations: usize,
    pub latency_ms: u64,
    pub token_cost: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub corpus_version: String,
    pub runs: BTreeMap<String, Metrics>,
}

impl Report {
    pub fn pass_rate(&self) -> f64 {
        let total = self
            .runs
            .values()
            .map(|metrics| metrics.tests_total)
            .sum::<usize>();
        let passed = self
            .runs
            .values()
            .map(|metrics| metrics.tests_passed)
            .sum::<usize>();
        if total == 0 {
            0.0
        } else {
            passed as f64 / total as f64
        }
    }
}

pub fn load_corpus(source: &str) -> Result<Corpus, String> {
    let value: toml::Value = toml::from_str(source).map_err(|error| error.to_string())?;
    let version = value
        .get("version")
        .and_then(toml::Value::as_str)
        .ok_or_else(|| "corpus has no version".to_owned())?
        .to_owned();
    let tasks = value
        .get("task")
        .and_then(toml::Value::as_array)
        .ok_or_else(|| "corpus has no task list".to_owned())?
        .iter()
        .map(|task| {
            let text = |name: &str| {
                task.get(name)
                    .and_then(toml::Value::as_str)
                    .map(str::to_owned)
                    .ok_or_else(|| format!("benchmark task is missing `{name}`"))
            };
            Ok(Task {
                id: text("id")?,
                category: text("category")?,
                prompt: text("prompt")?,
                initial: text("initial")?,
                hidden_test: text("hidden_test")?,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(Corpus { version, tasks })
}

pub fn evaluate(corpus: &Corpus, metrics: BTreeMap<String, Metrics>) -> Report {
    let runs = corpus
        .tasks
        .iter()
        .filter_map(|task| {
            metrics
                .get(&task.id)
                .cloned()
                .map(|metric| (task.id.clone(), metric))
        })
        .collect();
    Report {
        corpus_version: corpus.version.clone(),
        runs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corpus_is_versioned_and_has_hidden_tests() {
        let corpus = load_corpus(include_str!("../tests/fixtures/fugue-bench.toml")).unwrap();
        assert!(!corpus.version.is_empty());
        assert!(corpus.tasks.len() >= 3);
        assert!(corpus.tasks.iter().all(|task| !task.hidden_test.is_empty()));
    }

    #[test]
    fn report_aggregates_metrics_deterministically() {
        let corpus = load_corpus(include_str!("../tests/fixtures/fugue-bench.toml")).unwrap();
        let id = corpus.tasks[0].id.clone();
        let metrics = BTreeMap::from([(
            id.clone(),
            Metrics {
                first_pass_compile: true,
                tests_passed: 1,
                tests_total: 1,
                regressions: 0,
                repair_iterations: 0,
                latency_ms: 4,
                token_cost: Some(1.5),
            },
        )]);
        let report = evaluate(&corpus, metrics);
        assert_eq!(report.pass_rate(), 1.0);
        assert_eq!(report.runs[&id].latency_ms, 4);
    }
}
