pub mod edit;
pub mod graph;
pub mod inspect;
pub mod list_bundle;
pub mod parse_yaml;
pub mod registry;
pub mod skill;
pub mod stats;

use anyhow::{Context, Result};
use serde::Serialize;
use std::io::{self, Write};

pub(crate) fn write_stdout(bytes: impl AsRef<[u8]>) -> Result<()> {
    let mut stdout = io::stdout().lock();
    stdout.write_all(bytes.as_ref()).context("write stdout")?;
    stdout.flush().context("flush stdout")
}

pub(crate) fn write_json_stdout(value: &impl Serialize) -> Result<()> {
    let mut bytes = serde_json::to_vec(value)?;
    bytes.push(b'\n');
    write_stdout(bytes)
}
