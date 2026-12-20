use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand, ValueEnum};
use serde_json::{Value, json};
use std::{
    env, fs,
    path::{Path, PathBuf},
};

const SKILL_NAME: &str = "unity-asset-search";
const SKILL_MD: &str = include_str!("../../../../../skills/unity-asset-search/SKILL.md");

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum SkillTarget {
    /// Universal Agent Skills directory (~/.agents/skills or <project>/.agents/skills).
    Agents,
    /// Claude Code skills directory (~/.claude/skills or <project>/.claude/skills).
    Claude,
    /// Codex skills directory (~/.codex/skills or <project>/.codex/skills).
    Codex,
}

impl SkillTarget {
    fn rel_dir(self) -> &'static str {
        match self {
            Self::Agents => ".agents/skills",
            Self::Claude => ".claude/skills",
            Self::Codex => ".codex/skills",
        }
    }
}

#[derive(Debug, Args)]
pub struct SkillArgs {
    #[command(subcommand)]
    pub command: SkillCommand,
}

#[derive(Debug, Subcommand)]
pub enum SkillCommand {
    /// Install the embedded SKILL.md into an AI agent skills directory.
    Install {
        /// Target agent skills layout.
        #[arg(long, value_enum, default_value_t = SkillTarget::Agents)]
        target: SkillTarget,
        /// Install into the current Unity project instead of the user's home directory.
        #[arg(long)]
        local: bool,
        /// Override the parent skills directory directly.
        #[arg(long, value_name = "DIR")]
        dir: Option<PathBuf>,
    },
    /// Print the embedded SKILL.md to stdout.
    Print,
}

pub enum SkillOutcome {
    Printed(&'static str),
    Installed(Value),
}

pub fn run(args: &super::Args, skill: &SkillArgs) -> Result<SkillOutcome> {
    match &skill.command {
        SkillCommand::Print => Ok(SkillOutcome::Printed(SKILL_MD)),
        SkillCommand::Install { target, local, dir } => {
            let base = if let Some(explicit) = dir {
                explicit.clone()
            } else if *local {
                args.project_root()?.join(target.rel_dir())
            } else {
                home_dir()
                    .context("could not determine home directory; pass --dir or --project")?
                    .join(target.rel_dir())
            };
            let dest = base.join(SKILL_NAME).join("SKILL.md");
            let status = install_to(&dest)?;
            Ok(SkillOutcome::Installed(json!({
                "ok": true,
                "skill": SKILL_NAME,
                "status": status,
                "path": dest.display().to_string(),
            })))
        }
    }
}

fn home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    let keys = ["USERPROFILE", "HOME"];
    #[cfg(not(windows))]
    let keys = ["HOME"];
    for key in keys {
        if let Some(val) = env::var_os(key).filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(val));
        }
    }
    None
}

fn install_to(dest: &Path) -> Result<&'static str> {
    let existed = dest.exists();
    if existed {
        if dest.is_dir() {
            bail!("destination is a directory: {}", dest.display());
        }
        if let Ok(existing) = fs::read_to_string(dest)
            && existing == SKILL_MD
        {
            return Ok("unchanged");
        }
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("create skill directory {}", parent.display()))?;
    }
    fs::write(dest, SKILL_MD).with_context(|| format!("write {}", dest.display()))?;
    Ok(if existed { "updated" } else { "installed" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_search_skill_installs_and_is_idempotent() {
        let temp = tempfile::tempdir().unwrap();
        let dest = temp.path().join(SKILL_NAME).join("SKILL.md");
        assert_eq!(install_to(&dest).unwrap(), "installed");
        assert_eq!(fs::read_to_string(&dest).unwrap(), SKILL_MD);
        assert_eq!(install_to(&dest).unwrap(), "unchanged");
        fs::write(&dest, "outdated").unwrap();
        assert_eq!(install_to(&dest).unwrap(), "updated");
        assert_eq!(fs::read_to_string(&dest).unwrap(), SKILL_MD);
    }

    #[test]
    fn clap_parses_skill_install_alongside_global_project_flag() {
        use clap::Parser;
        let parsed = super::super::Args::try_parse_from([
            "unity-asset-search",
            "-p",
            ".",
            "skill",
            "install",
            "--local",
            "--target",
            "claude",
        ])
        .unwrap();
        assert!(matches!(parsed.cmd, super::super::Cmd::Skill(_)));
        let parsed_default =
            super::super::Args::try_parse_from(["unity-asset-search", "skill", "install"]).unwrap();
        assert!(matches!(parsed_default.cmd, super::super::Cmd::Skill(_)));
    }
}
