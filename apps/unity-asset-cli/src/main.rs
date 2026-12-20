mod cli;
mod commands;
mod export;
mod scan;
use anyhow::Result;
use clap::Parser;
use cli::{Cli, Command::*};
use commands::*;

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let cli = Cli::parse();
    if let Skill(args) = cli.command {
        return skill::run(args);
    }
    let resolver = registry::load(&cli)?;
    let jobs = cli.jobs;
    match cli.command {
        Skill(_) => unreachable!(),
        ParseYaml { input, format } => parse_yaml::run(input.path(), format, jobs),
        ListBundle { input, json } => list_bundle::run(input.path(), json, resolver.limits),
        ListObjects(a) => inspect::list(a, resolver),
        FindObject {
            input,
            pattern,
            json,
        } => inspect::find(input.path(), &pattern, json, resolver),
        InspectObject(a) => inspect::inspect(a, resolver),
        ScanPptr(a) => graph::run(a, true, resolver),
        Deps(a) | ProjectGraph(a) => graph::run(a, false, resolver),
        Stats(a) => stats::run(a, false, jobs, resolver.limits),
        StatsPathid(a) => stats::run(a, true, jobs, resolver.limits),
        DumpRegistry {
            ref path,
            ref input,
            ref output,
            ref unity_version,
        } => registry::dump(
            &cli,
            path.as_deref().or(input.as_deref()),
            output,
            unity_version.as_deref(),
            resolver,
        ),
        Export(a) => export::run(a, jobs, resolver, &cli.typetree_registry),
        Repack(a) => edit::repack(a, resolver.limits),
        EditYaml(a) => edit::yaml(a),
        #[cfg(feature = "decode")]
        EditTexture(a) => edit::texture(a, resolver),
        EditTextAsset(a) => edit::text(a, resolver),
    }
}
