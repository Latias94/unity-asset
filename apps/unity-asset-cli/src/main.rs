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
    let resolver = registry::load(&cli.typetree_registry)?;
    let jobs = cli.jobs;
    match cli.command {
        ParseYaml { input, format } => parse_yaml::run(input.path(), format, jobs),
        ListBundle { input, json } => list_bundle::run(input.path(), json),
        ListObjects(a) => inspect::list(a, resolver),
        FindObject {
            input,
            pattern,
            json,
        } => inspect::find(input.path(), &pattern, json, resolver),
        InspectObject(a) => inspect::inspect(a, resolver),
        ScanPptr(a) => graph::run(a, true, resolver),
        Deps(a) | ProjectGraph(a) => graph::run(a, false, resolver),
        Stats(a) => stats::run(a, false, jobs),
        StatsPathid(a) => stats::run(a, true, jobs),
        DumpRegistry { input, output } => registry::dump(input.path(), &output),
        Export(a) => export::run(a, jobs, resolver, &cli.typetree_registry),
        Repack(a) => edit::repack(a),
        EditYaml(a) => edit::yaml(a),
        EditTextAsset(a) => edit::text(a, resolver),
    }
}
