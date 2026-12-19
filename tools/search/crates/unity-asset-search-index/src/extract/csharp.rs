use crate::{scan::ScannedFile, state::ScriptGuidEntry};
use regex::Regex;
use std::sync::LazyLock;
use unity_asset_search_core::to_terms;

pub(crate) fn script(
    file: &ScannedFile,
    source: &str,
    max_symbols: usize,
    max_bytes: usize,
) -> ScriptGuidEntry {
    let symbols = symbols(source, max_symbols, max_bytes);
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

pub(crate) fn symbols(source: &str, max_symbols: usize, max_bytes: usize) -> Vec<String> {
    static SYMBOL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"\b(?:namespace|class|struct|interface|enum|record(?:\s+(?:class|struct))?)\s+([\w.]+)"
        )
        .expect("C# declaration pattern")
    });
    let mut bytes = 0usize;
    SYMBOL
        .captures_iter(source)
        .filter_map(|capture| {
            if bytes >= max_bytes || max_symbols == 0 {
                return None;
            }
            let symbol = capture.get(1)?.as_str();
            let size = symbol.len();
            if bytes.saturating_add(size) > max_bytes {
                return None;
            }
            bytes = bytes.saturating_add(size);
            Some(symbol.to_owned())
        })
        .take(max_symbols)
        .collect()
}
