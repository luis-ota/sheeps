//! Saída humana, `--plain` e JSON, com stdout limpo.

use std::io::IsTerminal;

use serde::Serialize;

use crate::error::AppError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputMode {
    Human,
    Json,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Output {
    pub mode: OutputMode,
    pub quiet: bool,
    pub color: bool,
}

impl Output {
    pub fn resolve(json: bool, plain: bool, quiet: bool) -> Self {
        let color = !plain && std::env::var_os("NO_COLOR").is_none();
        let mode = if json || (!plain && !std::io::stdout().is_terminal()) {
            OutputMode::Json
        } else {
            OutputMode::Human
        };
        Self { mode, quiet, color }
    }

    pub fn json(&self) -> bool {
        self.mode == OutputMode::Json
    }

    pub fn success<T: Serialize>(
        &self,
        value: &T,
        human: Option<String>,
    ) -> Result<(), AppError> {
        if self.quiet {
            return Ok(());
        }
        match self.mode {
            OutputMode::Json => println!("{}", serde_json::to_string(value)?),
            OutputMode::Human => println!("{}", human.unwrap_or_else(|| default_human(value))),
        }
        Ok(())
    }

    pub fn error(&self, error: &AppError) -> Result<(), AppError> {
        let envelope = crate::error::ErrorEnvelope {
            error: error.clone(),
        };
        eprintln!("{}", serde_json::to_string(&envelope)?);
        Ok(())
    }

    pub fn diagnostic(&self, message: &str) {
        if !self.quiet && !self.json() {
            eprintln!("🐑 {message}");
        }
    }
}

pub fn default_human<T: Serialize>(value: &T) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| "saída indisponível".to_owned())
}

pub fn jsonl<T: Serialize>(values: impl IntoIterator<Item = T>) -> Result<String, AppError> {
    let mut lines = Vec::new();
    for value in values {
        lines.push(serde_json::to_string(&value)?);
    }
    Ok(lines.join("\n"))
}

pub fn shorten_path(path: &str, max_columns: usize) -> String {
    let mut parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    let mut rendered = path.to_owned();
    while parts.len() > 2 {
        rendered = parts
            .iter()
            .map(|part| (*part).to_owned())
            .collect::<Vec<_>>()
            .join("/");
        if rendered.chars().count() <= max_columns {
            return rendered;
        }
        rendered = format!("…/{}", parts[parts.len() - 1]);
        if rendered.chars().count() <= max_columns {
            return rendered;
        }
        parts.remove(0);
    }
    if rendered.chars().count() > max_columns {
        return rendered
            .chars()
            .take(max_columns.saturating_sub(1))
            .collect::<String>()
            + "…";
    }
    rendered
}

pub fn human_ls(document: &serde_json::Value, max_columns: usize) -> String {
    let mut lines = Vec::new();
    let herd = document
        .get("herd")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("default");
    let gates = document
        .get("gates")
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default();
    let sheep = document
        .get("sheep")
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default();
    lines.push(format!(
        "SHEEPS {herd:<width$}",
        herd = herd,
        width = 8.max(20usize.saturating_sub(herd.len()))
    ));
    lines.push("STATE   SHEEP       JOB                    AGE   NEXT".to_owned());

    for gate in &gates {
        let name = gate
            .get("bot")
            .and_then(|bot| bot.get("name"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or("?");
        let action = gate
            .get("action")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("inspecionar");
        let reason = gate
            .get("reason")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        lines.push(truncate(
            &format!("[!] {name:<10} {reason:<21} —     {action}"),
            max_columns,
        ));
    }
    for item in &sheep {
        let name = item
            .get("name")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("?");
        let run = item.get("run").cloned().unwrap_or(serde_json::Value::Null);
        let state = run
            .get("observed")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("unknown");
        let task = run
            .get("task")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let age = run
            .get("created_at_ms")
            .and_then(serde_json::Value::as_u64)
            .map(age_text)
            .unwrap_or_else(|| "—".to_owned());
        let symbol = match state {
            "running" => "~",
            "ready" => "✓",
            "failed" | "timed_out" => "x",
            _ => "?",
        };
        lines.push(truncate(
            &format!("[{symbol}] {name:<10} {task:<21} {age:<6}"),
            max_columns,
        ));
    }
    if lines.len() == 2 {
        lines.push("Nenhuma ovelha ativa. Use `sheep new`.".to_owned());
    }
    lines.join("\n")
}

pub fn human_approvals(document: &serde_json::Value, max_columns: usize) -> String {
    let gates = document
        .get("gates")
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default();
    if gates.is_empty() {
        return "Nenhum portão pendente.".to_owned();
    }
    let mut lines = vec!["GATE    OVELHA     ACAO                 EXPIRA".to_owned()];
    for gate in gates {
        let id = gate.get("id").and_then(serde_json::Value::as_str).unwrap_or("?");
        let bot = gate
            .get("bot_id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("?");
        let action = gate
            .get("action")
            .map(|action| {
                serde_json::from_value::<crate::model::ExternalAction>(action.clone())
                    .ok()
                    .map(|action| action.as_str())
                    .unwrap_or("acao")
            })
            .unwrap_or("acao");
        lines.push(truncate(
            &format!("{id:<8} {bot:<11} {action:<21} {}", gate.get("expires_at_ms").and_then(serde_json::Value::as_u64).unwrap_or(0)),
            max_columns,
        ));
    }
    lines.join("\n")
}

pub fn truncate(text: &str, max_columns: usize) -> String {
    if max_columns == 0 || text.chars().count() <= max_columns {
        return text.to_owned();
    }
    let mut rendered: String = text.chars().take(max_columns.saturating_sub(1)).collect();
    rendered.push('…');
    rendered
}

fn age_text(ms: u64) -> String {
    let now = crate::util::now_ms();
    let age = now.saturating_sub(ms) / 1_000;
    if age < 60 {
        format!("{age:02}m")
    } else {
        format!("{}m", age / 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipe_sem_tty_usa_json() {
        let output = Output::resolve(false, false, false);
        assert_eq!(output.mode, OutputMode::Json);
        assert!(output.json());
    }

    #[test]
    fn plain_forca_humano_sem_cor() {
        let output = Output::resolve(false, true, false);
        assert_eq!(output.mode, OutputMode::Human);
        assert!(!output.color);
    }

    #[test]
    fn gates_ficam_no_topo_e_linha_nao_passa_de_80() {
        let document = serde_json::json!({
            "herd": "laptop",
            "gates": [
                {"id":"g2","bot":{"name":"fix"},"action":"git_push","reason":"push"},
                {"id":"g1","bot":{"name":"long-name-ovelha"},"action":"deploy","reason":"rollback"}
            ],
            "sheep": [
                {"name":"review","run":{"observed":"running","task":"review diff","created_at_ms":1}},
                {"name":"test","run":{"observed":"ready","task":"tests","created_at_ms":1}}
            ]
        });
        let rendered = human_ls(&document, 80);
        let first = rendered.lines().nth(2).unwrap();
        assert!(first.starts_with("[!]"));
        for line in rendered.lines() {
            assert!(line.chars().count() <= 80);
        }
    }

    #[test]
    fn caminho_longo_e_encurtado_sem_quebrar_contrato() {
        assert!(shorten_path("/muito/longo/caminho/repo", 24).starts_with("…/"));
        assert_eq!(shorten_path("repo", 24), "repo");
    }

    #[test]
    fn jsonl_emite_uma_linha_por_evento() {
        let text = jsonl([serde_json::json!({"a":1}), serde_json::json!({"a":2})]).unwrap();
        assert_eq!(text.lines().count(), 2);
    }
}
