use super::{Args, Cmd, OutputFormat};
use anyhow::Result;
use serde_json::Value;
use std::collections::HashSet;

pub fn render(args: &Args, value: &Value) -> Result<String> {
    if args.json || matches!(args.format, OutputFormat::Json) {
        return Ok(serde_json::to_string_pretty(value)?);
    }
    let text = match args.cmd {
        Cmd::Search { .. } | Cmd::Refs(_) => {
            hits(value, matches!(args.format, OutputFormat::Paths))
        }
        Cmd::Suggest { .. } => value["suggestions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("\n"),
        Cmd::Status => status(value),
        Cmd::Health => format!(
            "ok={} api={} version={}",
            value["ok"],
            value["api_version"],
            value["version"].as_str().unwrap_or_default()
        ),
        Cmd::Reindex { .. } => if value["indexing"] == true {
            if value["started"] == true {
                "reindex started"
            } else {
                "reindex queued"
            }
        } else {
            "reindex complete"
        }
        .to_owned(),
        Cmd::Daemon(_) => {
            if value["running"] == true {
                let state = if value["started"] == true {
                    "started"
                } else {
                    "running"
                };
                format!(
                    "{state} {} {}",
                    value["url"].as_str().unwrap_or_default(),
                    status(&value["status"])
                )
            } else {
                "stopped".to_owned()
            }
        }
        Cmd::Skill(_) => format!(
            "{} {} -> {}",
            value["status"].as_str().unwrap_or_default(),
            value["skill"].as_str().unwrap_or_default(),
            value["path"].as_str().unwrap_or_default()
        ),
        Cmd::Bench { .. } => unreachable!(),
    };
    Ok(text)
}

fn status(value: &Value) -> String {
    format!(
        "{} files={} docs={} indexing={} watcher_healthy={}",
        value["project_root"].as_str().unwrap_or_default(),
        value["indexed_files"],
        value["indexed_docs"],
        value["indexing"],
        value["watcher_healthy"]
    )
}

fn hits(value: &Value, paths_only: bool) -> String {
    let mut seen = HashSet::new();
    let mut lines = Vec::new();
    for hit in value["hits"].as_array().into_iter().flatten() {
        let Some(path) = hit["location"]["path"]
            .as_str()
            .or_else(|| hit["path"].as_str())
            .or_else(|| hit["source_path"].as_str())
        else {
            continue;
        };
        if paths_only {
            if seen.insert(path) {
                lines.push(path.to_owned());
            }
            continue;
        }
        let kind = hit["kind"]
            .as_str()
            .or_else(|| hit["source_kind"].as_str())
            .unwrap_or_default();
        let mut line = format!("{path}\t{kind}");
        if let Some(context) = hit["contexts"].as_array().and_then(|items| items.first()) {
            if let Some(field) = context["field_hint"].as_str() {
                line.push_str(&format!("\t{field}"));
            }
            if let Some(id) = context["target_file_id"].as_i64() {
                line.push_str(&format!(" #{id}"));
            }
        }
        lines.push(line);
    }
    if !paths_only && let Some(total) = value["total_hits"].as_u64() {
        let mut summary = format!("{}/{} hits", lines.len(), total);
        if let Some(cursor) = value["next_cursor"].as_str() {
            summary.push_str(&format!(" next_cursor={cursor}"));
        }
        lines.push(summary);
    }
    lines.join("\n")
}
