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

use unity_asset_binary::{BundleLimits, typetree::AssemblyTypeTreeGenerator};
#[derive(Clone)]
pub struct Resolver {
    pub schema: Option<Arc<dyn SchemaResolver>>,
    pub limits: BundleLimits,
    pub builtin: bool,
    pub inputs: Vec<PathBuf>,
    generator: Option<Arc<AssemblyTypeTreeGenerator>>,
}
fn parse_key(key: &str) -> Result<[u8; 16]> {
    if let Some(hex) = key.strip_prefix("hex:") {
        ensure!(
            hex.len() == 32 && hex.bytes().all(|digit| digit.is_ascii_hexdigit()),
            "expected 32 hexadecimal digits"
        );
        let mut bytes = [0; 16];
        for (index, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16)?;
        }
        Ok(bytes)
    } else {
        Ok(key
            .as_bytes()
            .try_into()
            .context("expected a 16-byte UnityCN key")?)
    }
}
pub fn load(cli: &crate::cli::Cli) -> Result<Resolver> {
    let mut limits = BundleLimits::default();
    if let Some(key) = &cli.unitycn_key {
        limits = limits.with_unitycn_key(parse_key(key)?);
    }
    let paths = &cli.typetree_registry;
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
    let inputs: Vec<_> = [&cli.managed_dir, &cli.il2cpp_metadata, &cli.il2cpp_binary]
        .into_iter()
        .flatten()
        .cloned()
        .collect();
    let generator = if inputs.is_empty() {
        None
    } else {
        let mut generator = AssemblyTypeTreeGenerator::new("2021.3.0f1");
        if let Some(dir) = &cli.managed_dir {
            generator.load_managed_dir(dir)?;
        }
        if let Some(path) = &cli.il2cpp_metadata {
            let metadata = fs::read(path)?;
            if let Some(binary) = &cli.il2cpp_binary {
                generator.load_il2cpp(&fs::read(binary)?, &metadata)?;
            } else {
                generator.load_il2cpp_metadata(&metadata)?;
            }
        }
        let shared = Arc::new(generator);
        registry.0.push(shared.clone());
        Some(shared)
    };
    Ok(Resolver {
        schema: (!registry.0.is_empty()).then(|| Arc::new(registry) as Arc<dyn SchemaResolver>),
        limits,
        builtin: !cli.no_builtin_tpk,
        inputs,
        generator,
    })
}
pub fn environment(input: &Path, resolver: Resolver) -> Result<Environment> {
    let mut env = Environment::new();
    env.set_unitycn_key(resolver.limits.unitycn_key);
    env.set_use_builtin_tpk(resolver.builtin);
    env.set_schema_resolver(resolver.schema);
    if input.is_dir() {
        env.load_project(input)
    } else {
        env.load_file(input).map(|_| ())
    }
    .with_context(|| input.display().to_string())?;
    Ok(env)
}
pub fn dump(input: Option<&Path>, output: &Path, resolver: Resolver) -> Result<()> {
    ensure!(
        input.is_some() || resolver.generator.is_some(),
        "supply INPUT, --managed-dir or --il2cpp-metadata"
    );
    let mut entries = vec![];
    if let Some(generator) = &resolver.generator {
        for (assembly, full_name, tree) in generator.generate_all() {
            entries.push(json!({"class_id":114,"assembly":assembly,"full_name":full_name,"mode":"Release","type_tree":{"nodes":tree.nodes()}}));
        }
    }
    let env = match input {
        Some(path) => environment(path, resolver)?,
        None => Environment::new(),
    };
    for src in env.sources().iter().filter(|s| !s.is_dependency) {
        for (_, f) in src.serialized_files() {
            for t in f.types() {
                if let Some(tree) = &t.type_tree {
                    entries.push(json!({"class_id":t.class_id,"unity_version":f.unity_version(),"script_id":t.script_id.map(|s|s.to_hex()),"mode":if f.target_platform()==-2{"Editor"}else{"Release"},"type_tree":{"nodes":tree.nodes()}}));
                }
            }
        }
    }
    ensure!(!entries.is_empty(), "no embedded or generated type trees");
    serde_json::to_writer_pretty(
        fs::File::create_new(output)?,
        &json!({"schema":2,"entries":entries}),
    )?;
    Ok(())
}
