use super::{write_json_stdout, write_stdout};
use anyhow::Result;
use serde_json::json;
use std::{fs, path::Path};
use unity_asset_binary::AssetBundle;

pub fn run(path: &Path, json: bool, limits: unity_asset_binary::BundleLimits) -> Result<()> {
    let bundle = AssetBundle::from_bytes_with_limits(fs::read(path)?, limits)?;
    let mut rows = vec![];
    for (i, n) in bundle.nodes().iter().enumerate() {
        let kind = if bundle.node_is_serialized_file(i) {
            "SerializedFile"
        } else {
            "Resource"
        };
        if json {
            rows.push(json!({"index":i,"name":n.name,"kind":kind,"flags":n.flags,"offset":n.offset,"size":n.size}))
        } else {
            write_stdout(format!(
                "[{i}] {} flags={} offset={} size={} kind={kind}\n",
                n.name, n.flags, n.offset, n.size
            ))?;
        }
    }
    if json {
        write_json_stdout(&rows)?;
    }
    Ok(())
}
