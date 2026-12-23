//! Headless UI descriptors, snapshot bindings and command authorization.
//!
//! Browser rendering and runtime execution live outside this crate. A
//! `HeadlessUi` mount consumes committed values and accepts or rejects typed
//! commands using the same capability/revision/expiry checks as the runtime
//! boundary.

use std::collections::BTreeMap;
#[cfg(test)]
use std::collections::BTreeSet;

use fugue_lang_core::ir::{Graph, Structure, StructureValue, Value};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiDiagnostic {
    pub code: &'static str,
    pub message: String,
}

impl std::fmt::Display for UiDiagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "error[{}]: {}", self.code, self.message)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Widget {
    pub id: String,
    pub kind: String,
    pub label: String,
    pub text: String,
    pub min: f64,
    pub max: f64,
    pub value: String,
    pub command: String,
    pub capability: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    pub id: String,
    pub widgets: Vec<Widget>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub id: String,
    pub columns: Vec<Column>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Panel {
    pub id: String,
    pub title: String,
    pub rows: Vec<Row>,
}

fn error(code: &'static str, message: impl Into<String>) -> UiDiagnostic {
    UiDiagnostic {
        code,
        message: message.into(),
    }
}

fn record<'a>(
    value: &'a StructureValue,
    what: &str,
) -> Result<&'a BTreeMap<String, StructureValue>, UiDiagnostic> {
    match value {
        StructureValue::Record(fields) => Ok(fields),
        _ => Err(error("E_UI_VALUE", format!("{what} must be a record"))),
    }
}

fn string(
    fields: &BTreeMap<String, StructureValue>,
    name: &str,
    what: &str,
) -> Result<String, UiDiagnostic> {
    match fields.get(name) {
        Some(StructureValue::String(value)) => Ok(value.clone()),
        Some(_) => Err(error(
            "E_UI_VALUE",
            format!("{what} field `{name}` must be a String"),
        )),
        None => Err(error(
            "E_UI_VALUE",
            format!("{what} is missing field `{name}`"),
        )),
    }
}

fn scalar(
    fields: &BTreeMap<String, StructureValue>,
    name: &str,
    what: &str,
) -> Result<f64, UiDiagnostic> {
    match fields.get(name) {
        Some(StructureValue::F64(value)) => Ok(*value),
        Some(StructureValue::I64(value)) => Ok(*value as f64),
        Some(_) => Err(error(
            "E_UI_VALUE",
            format!("{what} field `{name}` must be numeric"),
        )),
        None => Err(error(
            "E_UI_VALUE",
            format!("{what} is missing field `{name}`"),
        )),
    }
}

fn list<'a>(
    fields: &'a BTreeMap<String, StructureValue>,
    name: &str,
    what: &str,
) -> Result<&'a [StructureValue], UiDiagnostic> {
    match fields.get(name) {
        Some(StructureValue::List(values)) => Ok(values),
        Some(_) => Err(error(
            "E_UI_VALUE",
            format!("{what} field `{name}` must be a list"),
        )),
        None => Err(error(
            "E_UI_VALUE",
            format!("{what} is missing field `{name}`"),
        )),
    }
}

fn parse_widget(value: &StructureValue, column: &str) -> Result<Widget, UiDiagnostic> {
    let fields = record(value, "widget")?;
    let id = string(fields, "id", "widget")?;
    let what = format!("widget `{id}` in column `{column}`");
    Ok(Widget {
        id,
        kind: string(fields, "kind", &what)?,
        label: string(fields, "label", &what)?,
        text: string(fields, "text", &what)?,
        min: scalar(fields, "min", &what)?,
        max: scalar(fields, "max", &what)?,
        value: string(fields, "value", &what)?,
        command: string(fields, "command", &what)?,
        capability: string(fields, "capability", &what)?,
    })
}

pub fn extract_panel(graph: &Graph) -> Result<Panel, UiDiagnostic> {
    let structure: &Structure = graph
        .structures
        .iter()
        .find(|structure| matches!(structure.schema.as_str(), "ui::Panel" | "ui.Panel"))
        .ok_or_else(|| error("E_UI_PANEL", "graph has no ui::Panel structure"))?;
    let fields = record(&structure.value, "panel")?;
    let mut rows = Vec::new();
    for value in list(fields, "rows", "panel")? {
        let row = record(value, "panel row")?;
        let row_id = string(row, "id", "panel row")?;
        let mut columns = Vec::new();
        for value in list(row, "columns", &format!("row `{row_id}`"))? {
            let column = record(value, "panel column")?;
            let column_id = string(column, "id", "panel column")?;
            let mut widgets = Vec::new();
            for value in list(column, "widgets", &format!("column `{column_id}`"))? {
                widgets.push(parse_widget(value, &column_id)?);
            }
            columns.push(Column {
                id: column_id,
                widgets,
            });
        }
        rows.push(Row {
            id: row_id,
            columns,
        });
    }
    Ok(Panel {
        id: string(fields, "id", "panel")?,
        title: string(fields, "title", "panel")?,
        rows,
    })
}

#[cfg(test)]
pub fn validate_panel(panel: &Panel) -> Vec<UiDiagnostic> {
    let mut diagnostics = Vec::new();
    if panel.id.trim().is_empty() {
        diagnostics.push(error("E_UI_PANEL", "panel id is empty"));
    }
    let mut ids = BTreeSet::new();
    for row in &panel.rows {
        if row.id.trim().is_empty() {
            diagnostics.push(error("E_UI_LAYOUT", "row id is empty"));
        } else if !ids.insert(row.id.clone()) {
            diagnostics.push(error(
                "E_UI_DUPLICATE_ID",
                format!("UI id `{}` is declared twice", row.id),
            ));
        }
        for column in &row.columns {
            if column.id.trim().is_empty() {
                diagnostics.push(error("E_UI_LAYOUT", "column id is empty"));
            } else if !ids.insert(column.id.clone()) {
                diagnostics.push(error(
                    "E_UI_DUPLICATE_ID",
                    format!("UI id `{}` is declared twice", column.id),
                ));
            }
            for widget in &column.widgets {
                if widget.id.trim().is_empty() {
                    diagnostics.push(error("E_UI_WIDGET", "widget id is empty"));
                } else if !ids.insert(widget.id.clone()) {
                    diagnostics.push(error(
                        "E_UI_DUPLICATE_ID",
                        format!("UI id `{}` is declared twice", widget.id),
                    ));
                }
                let kind_ok = matches!(
                    widget.kind.as_str(),
                    "text" | "button" | "slider" | "toggle" | "indicator" | "input"
                );
                if !kind_ok {
                    diagnostics.push(error(
                        "E_UI_WIDGET_KIND",
                        format!("widget `{}` has unknown kind `{}`", widget.id, widget.kind),
                    ));
                }
                if widget.kind == "slider"
                    && (!widget.min.is_finite()
                        || !widget.max.is_finite()
                        || widget.min >= widget.max)
                {
                    diagnostics.push(error(
                        "E_UI_WIDGET_RANGE",
                        format!("slider `{}` has an invalid range", widget.id),
                    ));
                }
                if matches!(
                    widget.kind.as_str(),
                    "button" | "slider" | "toggle" | "input"
                ) && (widget.command.trim().is_empty() || widget.capability.trim().is_empty())
                {
                    diagnostics.push(error(
                        "E_UI_WIDGET_COMMAND",
                        format!(
                            "interactive widget `{}` needs a command and capability",
                            widget.id
                        ),
                    ));
                }
            }
        }
    }
    diagnostics
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandStatus {
    Pending,
    Accepted,
    Rejected(String),
    Executed,
    Confirmed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct UiCommand {
    pub session_id: String,
    pub instance_id: String,
    pub panel_id: String,
    pub widget_id: String,
    pub command_id: String,
    pub revision: u64,
    pub capability: String,
    pub payload: Value,
    pub issued_at_ns: i64,
    pub expires_at_ns: i64,
}

impl UiCommand {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        panel_id: impl Into<String>,
        widget_id: impl Into<String>,
        command_id: impl Into<String>,
        revision: u64,
        capability: impl Into<String>,
        payload: Value,
        issued_at_ns: i64,
        expires_at_ns: i64,
    ) -> Self {
        Self {
            session_id: String::new(),
            instance_id: String::new(),
            panel_id: panel_id.into(),
            widget_id: widget_id.into(),
            command_id: command_id.into(),
            revision,
            capability: capability.into(),
            payload,
            issued_at_ns,
            expires_at_ns,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CommandOutcome {
    pub command_id: String,
    pub status: CommandStatus,
    pub message: String,
}

#[derive(Clone, Debug)]
pub struct HeadlessUi {
    pub panel: Panel,
    pub revision: u64,
    pub sequence: u64,
    values: BTreeMap<String, Value>,
    outcomes: Vec<CommandOutcome>,
}

impl HeadlessUi {
    pub fn mount(panel: Panel, revision: u64) -> Self {
        Self {
            panel,
            revision,
            sequence: 0,
            values: BTreeMap::new(),
            outcomes: Vec::new(),
        }
    }

    pub fn apply_snapshot(&mut self, sequence: u64, values: BTreeMap<String, Value>) {
        self.sequence = sequence;
        self.values = values;
    }

    pub fn value(&self, binding: &str) -> Option<&Value> {
        self.values.get(binding)
    }

    pub fn values(&self) -> &BTreeMap<String, Value> {
        &self.values
    }

    pub fn widget(&self, widget_id: &str) -> Option<&Widget> {
        self.panel
            .rows
            .iter()
            .flat_map(|row| &row.columns)
            .flat_map(|column| &column.widgets)
            .find(|widget| widget.id == widget_id)
    }

    pub fn widget_value(&self, widget_id: &str) -> Option<&Value> {
        let widget = self
            .panel
            .rows
            .iter()
            .flat_map(|row| &row.columns)
            .flat_map(|column| &column.widgets)
            .find(|widget| widget.id == widget_id)?;
        self.values.get(&widget.value)
    }

    pub fn outcomes(&self) -> &[CommandOutcome] {
        &self.outcomes
    }

    pub fn submit_command(
        &mut self,
        command: &UiCommand,
        granted_capabilities: &[String],
        now_ns: i64,
    ) -> CommandOutcome {
        let widget = self
            .panel
            .rows
            .iter()
            .flat_map(|row| &row.columns)
            .flat_map(|column| &column.widgets)
            .find(|widget| widget.id == command.widget_id);
        let reject = |reason: String| CommandOutcome {
            command_id: command.command_id.clone(),
            status: CommandStatus::Rejected(reason.clone()),
            message: reason,
        };
        if command.panel_id != self.panel.id {
            return self.record(reject(format!(
                "panel `{}` does not match mounted panel `{}`",
                command.panel_id, self.panel.id
            )));
        }
        let Some(widget) = widget else {
            return self.record(reject(format!(
                "widget `{}` is not in panel `{}`",
                command.widget_id, self.panel.id
            )));
        };
        if command.revision != self.revision {
            return self.record(reject(format!(
                "command revision {} does not match mounted revision {}",
                command.revision, self.revision
            )));
        }
        if command.expires_at_ns <= now_ns {
            return self.record(reject(format!(
                "command `{}` expired at {}ns",
                command.command_id, command.expires_at_ns
            )));
        }
        if command.issued_at_ns > now_ns {
            return self.record(reject(format!(
                "command `{}` was issued in the future",
                command.command_id
            )));
        }
        if command.capability != widget.capability {
            return self.record(reject(format!(
                "command capability `{}` does not match widget capability `{}`",
                command.capability, widget.capability
            )));
        }
        if !granted_capabilities
            .iter()
            .any(|grant| grant == &command.capability)
        {
            return self.record(reject(format!(
                "missing capability `{}` for widget `{}`",
                command.capability, widget.id
            )));
        }
        let outcome = CommandOutcome {
            command_id: command.command_id.clone(),
            status: CommandStatus::Accepted,
            message: "accepted".to_owned(),
        };
        self.outcomes.push(outcome.clone());
        outcome
    }

    pub fn command_status(&self, command_id: &str) -> Option<&CommandStatus> {
        self.outcomes
            .iter()
            .find(|outcome| outcome.command_id == command_id)
            .map(|outcome| &outcome.status)
    }

    pub fn mark_executed(&mut self, command_id: &str) -> bool {
        if let Some(outcome) = self
            .outcomes
            .iter_mut()
            .find(|outcome| outcome.command_id == command_id)
        {
            outcome.status = CommandStatus::Executed;
            true
        } else {
            false
        }
    }

    pub fn confirm_command(&mut self, command_id: &str) -> bool {
        if let Some(outcome) = self
            .outcomes
            .iter_mut()
            .find(|outcome| outcome.command_id == command_id)
        {
            outcome.status = CommandStatus::Confirmed;
            true
        } else {
            false
        }
    }

    fn record(&mut self, outcome: CommandOutcome) -> CommandOutcome {
        self.outcomes.push(outcome.clone());
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panel() -> Panel {
        Panel {
            id: "foh".to_owned(),
            title: "FOH".to_owned(),
            rows: vec![Row {
                id: "r1".to_owned(),
                columns: vec![Column {
                    id: "c1".to_owned(),
                    widgets: vec![
                        Widget {
                            id: "level".to_owned(),
                            kind: "slider".to_owned(),
                            label: "Level".to_owned(),
                            text: String::new(),
                            min: 0.0,
                            max: 1.0,
                            value: "level.out".to_owned(),
                            command: "level".to_owned(),
                            capability: "lighting.control".to_owned(),
                        },
                        Widget {
                            id: "go".to_owned(),
                            kind: "button".to_owned(),
                            label: "GO".to_owned(),
                            text: String::new(),
                            min: 0.0,
                            max: 0.0,
                            value: String::new(),
                            command: "go".to_owned(),
                            capability: "cue.go".to_owned(),
                        },
                    ],
                }],
            }],
        }
    }

    fn command(widget: &str, id: &str, capability: &str, now: i64) -> UiCommand {
        UiCommand {
            session_id: "s1".to_owned(),
            instance_id: "i1".to_owned(),
            panel_id: "foh".to_owned(),
            widget_id: widget.to_owned(),
            command_id: id.to_owned(),
            revision: 3,
            capability: capability.to_owned(),
            payload: Value::F64(0.5),
            issued_at_ns: now,
            expires_at_ns: now + 1_000,
        }
    }

    #[test]
    fn snapshots_update_widget_bindings() {
        let panel = panel();
        assert!(validate_panel(&panel).is_empty());
        let mut ui = HeadlessUi::mount(panel, 3);
        ui.apply_snapshot(
            1,
            BTreeMap::from([("level.out".to_owned(), Value::F64(0.75))]),
        );
        assert_eq!(ui.widget_value("level"), Some(&Value::F64(0.75)));
    }

    #[test]
    fn unauthorized_and_stale_commands_are_rejected() {
        let mut ui = HeadlessUi::mount(panel(), 3);
        let unauthorized = ui.submit_command(&command("go", "c1", "cue.go", 100), &[], 100);
        assert!(matches!(unauthorized.status, CommandStatus::Rejected(_)));

        let mut stale_command = command("go", "c2", "cue.go", 0);
        stale_command.expires_at_ns = 500;
        let stale = ui.submit_command(&stale_command, &["cue.go".to_owned()], 1_000);
        assert!(matches!(stale.status, CommandStatus::Rejected(_)));

        let accepted = ui.submit_command(
            &command("go", "c3", "cue.go", 100),
            &["cue.go".to_owned()],
            100,
        );
        assert_eq!(accepted.status, CommandStatus::Accepted);
        assert!(ui.mark_executed("c3"));
        assert!(ui.confirm_command("c3"));
    }

    #[test]
    fn discrete_go_commands_are_not_coalesced() {
        let mut ui = HeadlessUi::mount(panel(), 3);
        let grants = ["cue.go".to_owned()];
        ui.submit_command(&command("go", "go-1", "cue.go", 100), &grants, 100);
        ui.submit_command(&command("go", "go-2", "cue.go", 101), &grants, 101);
        assert_eq!(ui.outcomes().len(), 2);
        assert_eq!(ui.outcomes()[0].command_id, "go-1");
        assert_eq!(ui.outcomes()[1].command_id, "go-2");
    }

    #[test]
    fn command_status_tracks_pending_to_confirmed_lifecycle() {
        let mut ui = HeadlessUi::mount(panel(), 3);
        let command = UiCommand::new("foh", "go", "go-status", 3, "cue.go", Value::Unit, 100, 200);
        let outcome = ui.submit_command(&command, &["cue.go".to_owned()], 100);
        assert_eq!(outcome.status, CommandStatus::Accepted);
        assert_eq!(
            ui.command_status("go-status"),
            Some(&CommandStatus::Accepted)
        );
        assert!(ui.mark_executed("go-status"));
        assert_eq!(
            ui.command_status("go-status"),
            Some(&CommandStatus::Executed)
        );
        assert!(ui.confirm_command("go-status"));
        assert_eq!(
            ui.command_status("go-status"),
            Some(&CommandStatus::Confirmed)
        );
    }
}
