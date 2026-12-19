use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
use unity_asset::Environment;
use unity_asset_binary::typetree::{
    AssetRipperTypeTreeGeneratorRegistry, CompositeTypeTreeRegistry, JsonTypeTreeRegistry,
    SchemaResolver, TpkTypeTreeRegistry,
};

pub type Resolver = Option<Arc<dyn SchemaResolver>>;
pub fn load(paths: &[PathBuf]) -> Result<Resolver> {
    if paths.is_empty() {
        return Ok(None);
    }
    let mut registry = CompositeTypeTreeRegistry::default();
    for p in paths {
        let source: Arc<dyn SchemaResolver> = if p.is_dir() {
            Arc::new(AssetRipperTypeTreeGeneratorRegistry::new_from_path(p)?)
        } else if p.extension().is_some_and(|s| s.eq_ignore_ascii_case("tpk")) {
            Arc::new(TpkTypeTreeRegistry::from_path(p)?)
        } else {
            Arc::new(JsonTypeTreeRegistry::from_path(p).with_context(|| p.display().to_string())?)
        };
        registry.0.push(source);
    }
    Ok(Some(Arc::new(registry)))
}
pub fn environment(input: &Path, resolver: Resolver) -> Result<Environment> {
    let mut env = Environment::load(input).with_context(|| input.display().to_string())?;
    env.set_schema_resolver(resolver);
    Ok(env)
}
pub fn dump(input: &Path, output: &Path) -> Result<()> {
    let env = Environment::load(input)?;
    let mut entries = vec![];
    for src in env.sources().iter().filter(|s| !s.is_dependency) {
        for (_, f) in src.serialized_files() {
            for t in f.types() {
                if let Some(tree) = &t.type_tree {
                    entries.push(json!({"class_id":t.class_id,"unity_version":f.unity_version(),"script_id":t.script_id.map(|s|s.to_hex()),"mode":if f.target_platform()==-2{"Editor"}else{"Release"},"type_tree":{"nodes":tree.nodes()}}));
                }
            }
        }
    }
    ensure!(!entries.is_empty(), "no embedded type trees");
    serde_json::to_writer_pretty(
        fs::File::create_new(output)?,
        &json!({"schema":2,"entries":entries}),
    )?;
    Ok(())
}
