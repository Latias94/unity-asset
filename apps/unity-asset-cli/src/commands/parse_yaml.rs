use super::write_stdout;
use crate::{cli::YamlFormat, scan};
use anyhow::{Context, Result};
use rayon::prelude::*;
use serde_json::json;
use std::path::Path;
use unity_asset_yaml::YamlDocument;

fn render(path: &Path, format: YamlFormat) -> Result<String> {
    let doc = YamlDocument::load(path).with_context(|| path.display().to_string())?;
    let entries = doc.entries();
    let warnings = doc.warnings().len();
    if matches!(format, YamlFormat::Json) {
        let objects: Vec<_> = entries
            .iter()
            .map(|entry| {
                json!({
                    "anchor": entry.anchor,
                    "class_id": entry.class.class_id,
                    "class": entry.class.class_name,
                    "stripped": entry.stripped,
                    "properties": entry.class.properties()
                })
            })
            .collect();
        return Ok(json!({"file":path,"objects":objects,"warnings":warnings}).to_string());
    }
    let mut text = format!(
        "{}: {} objects, {warnings} warnings",
        path.display(),
        entries.len()
    );
    if matches!(format, YamlFormat::Detailed) {
        for entry in entries {
            let stripped = if entry.stripped { " stripped" } else { "" };
            let fields = serde_json::to_string_pretty(entry.class.properties())?;
            text.push_str(&format!(
                "\n&{} {}{stripped} {fields}",
                entry.anchor, entry.class.class_name
            ));
        }
    }
    Ok(text)
}

pub fn run(input: &Path, format: YamlFormat, jobs: usize) -> Result<()> {
    let files = scan::yaml(input)?;
    let rows = scan::pool(jobs)?
        .install(|| {
            files
                .par_iter()
                .map(|path| render(path, format))
                .collect::<Vec<_>>()
        })
        .into_iter()
        .collect::<Result<Vec<_>>>()?;
    if matches!(format, YamlFormat::Json) && input.is_dir() {
        write_stdout(format!("[{}]\n", rows.join(",")))
    } else {
        write_stdout(format!("{}\n", rows.join("\n")))
    }
}
