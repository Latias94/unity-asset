use super::{
    registry::{Resolver, environment},
    write_json_stdout, write_stdout,
};
use crate::cli::{Inspect, Kind, List};
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::path::Path;
use unity_asset::{Environment, ObjectId, ObjectView, class_name};
use unity_asset_binary::{ReadOptions, typetree::SchemaCoverage};

pub fn unique(env: &Environment, path_id: i64) -> Result<ObjectId> {
    let mut matches = env
        .objects()?
        .into_iter()
        .filter(|id| id.path_id().0 == path_id);
    let id = matches
        .next()
        .with_context(|| format!("path ID {path_id} not found"))?;
    ensure!(
        matches.next().is_none(),
        "ambiguous path ID {path_id}, select a unique object"
    );
    Ok(id)
}
pub fn list(args: List, resolver: Resolver) -> Result<()> {
    let env = environment(args.input.path(), resolver.clone())?;
    let mut rows = vec![];
    for s in env.sources().iter().filter(|s| !s.is_dependency) {
        let include = match args.kind {
            Kind::Auto => true,
            Kind::Bundle => s.bundle().is_some(),
            Kind::Serialized => s.bundle().is_none(),
            Kind::Web => matches!(s.origin, unity_asset::BinarySource::WebEntry { .. }),
        };
        if !include {
            continue;
        }
        for (file_index, f) in s.serialized_files() {
            for h in f.handles() {
                let o = h.info();
                let cid = o.class_id.0;
                if !args.class_id.is_empty() && !args.class_id.contains(&cid) {
                    continue;
                }
                let id = ObjectId::Binary {
                    source: s.id,
                    file_index,
                    path_id: o.path_id,
                };
                let key = env.locator(id)?.to_string();
                let name = h
                    .peek_name_with_options(ReadOptions {
                        resolver: resolver.schema.as_deref(),
                        use_builtin_tpk: resolver.builtin,
                        ..Default::default()
                    })
                    .unwrap_or_default();
                let class = class_name(cid).unwrap_or("Unknown");
                if args.json {
                    rows.push(json!({"key":key,"path_id":o.path_id,"class_id":cid,"class":class,"name":name,"size":o.bytes.len()}))
                } else {
                    write_stdout(format!(
                        "{} {class}({cid}) {} key={key}\n",
                        o.path_id,
                        name.unwrap_or_default()
                    ))?;
                }
            }
        }
    }
    if args.json {
        write_json_stdout(&rows)?;
    }
    Ok(())
}
pub fn find(input: &Path, pattern: &str, json: bool, resolver: Resolver) -> Result<()> {
    let env = environment(input, resolver)?;
    let mut rows = vec![];
    for m in env.snapshot().find_by_container(pattern)? {
        let asset = m
            .asset
            .map(|id| env.locator(id).map(|l| l.to_string()))
            .transpose()?;
        let preload = m
            .preload
            .into_iter()
            .map(|id| env.locator(id).map(|l| l.to_string()))
            .collect::<unity_asset::Result<Vec<_>>>()?;
        if json {
            rows.push(json!({"path":m.path,"key":asset,"preload":preload}))
        } else {
            write_stdout(format!(
                "{} key={} preload={}\n",
                m.path,
                asset.as_deref().unwrap_or("unresolved"),
                preload.join(",")
            ))?;
        }
    }
    if json {
        write_json_stdout(&rows)?;
    }
    Ok(())
}
pub fn inspect(args: Inspect, resolver: Resolver) -> Result<()> {
    let env = environment(args.input.path(), resolver.clone())?;
    let id = match args.key {
        Some(key) => env.locate(&key)?,
        None => unique(&env, args.path_id.context("missing path ID")?)?,
    };
    let view = env.snapshot();
    let decoded;
    let (class, coverage) = if let ObjectId::Binary {
        source,
        file_index,
        path_id,
    } = id
    {
        let h = env
            .source(source)?
            .serialized_file(file_index)?
            .object(path_id)
            .context("missing object")?;
        decoded = h.read_with_options(ReadOptions {
            resolver: resolver.schema.as_deref(),
            use_builtin_tpk: resolver.builtin,
            ..Default::default()
        })?;
        ensure!(
            !args.strict || decoded.coverage == SchemaCoverage::Complete,
            "incomplete schema coverage: {:?}",
            decoded.coverage
        );
        (&decoded.class, format!("{:?}", decoded.coverage))
    } else {
        (view.get_object(id)?, "YAML".to_owned())
    };
    let props = class.properties();
    if args.json {
        write_json_stdout(
            &json!({"key":env.locator(id)?.to_string(),"path_id":id.path_id(),"class_id":class.class_id,"class":class.class_name,"coverage":coverage,"properties":props}),
        )
    } else {
        write_stdout(format!(
            "{} {} ({coverage})\n{}\n",
            id.path_id(),
            class.class_name,
            serde_json::to_string_pretty(props)?
        ))
    }
}
