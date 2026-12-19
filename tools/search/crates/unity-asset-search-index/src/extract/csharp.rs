use crate::{scan::ScannedFile, state::ScriptGuidEntry};
use regex::Regex;
use std::sync::LazyLock;
use unity_asset_search_core::to_terms;

pub(crate) fn script(file: &ScannedFile, source: &str) -> ScriptGuidEntry {
    static SYMBOL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"\b(?:namespace|class|struct|interface|enum|record(?:\s+(?:class|struct))?)\s+([\w.]+)"
        )
        .expect("C# declaration pattern")
    });
    let symbols: Vec<_> = SYMBOL
        .captures_iter(source)
        .map(|m| m[1].to_owned())
        .collect();
    let terms = to_terms(&format!(
        "{} {} {}",
        file.name,
        file.rel_path,
        symbols.join(" ")
    ));
    ScriptGuidEntry {
        rel_path: file.rel_path.clone(),
        fingerprint: file.fingerprint,
        terms,
        symbols,
    }
}
