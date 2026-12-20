use crate::cli::{SkillArgs, SkillCommand, SkillTarget};
use crate::commands::write_stdout;
use anyhow::{Context, Result, bail};
use std::{
    env, fs,
    path::{Path, PathBuf},
};

const SKILL_NAME: &str = "unity-asset";
const SKILL_MD: &str = include_str!("../../SKILL.md");

pub fn run(args: SkillArgs) -> Result<()> {
    match args.command {
        SkillCommand::Print => write_stdout(SKILL_MD.as_bytes()),
        SkillCommand::Install { target, local, dir } => {
            let dest = resolve_destination(target, local, dir.as_deref())?;
            let status = install_to(&dest)?;
            write_stdout(format!("{status} {SKILL_NAME} -> {}\n", dest.display()))
        }
    }
}

fn resolve_destination(
    target: SkillTarget,
    project: bool,
    explicit_dir: Option<&Path>,
) -> Result<PathBuf> {
    let base = if let Some(dir) = explicit_dir {
        dir.to_path_buf()
    } else if project {
        env::current_dir()
            .context("resolve current directory")?
            .join(target.rel_dir())
    } else {
        home_dir()
            .context("could not determine home directory; pass --dir or --project")?
            .join(target.rel_dir())
    };
    Ok(base.join(SKILL_NAME).join("SKILL.md"))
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
    fn embedded_skill_matches_repository_root_skill() {
        let repo_skill =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills/unity-asset/SKILL.md");
        if repo_skill.is_file() {
            let repo_text = fs::read_to_string(&repo_skill)
                .unwrap()
                .replace("\r\n", "\n");
            let embedded = SKILL_MD.replace("\r\n", "\n");
            assert_eq!(
                embedded, repo_text,
                "apps/unity-asset-cli/SKILL.md drifted from skills/unity-asset/SKILL.md"
            );
        }
        assert!(
            SKILL_MD.starts_with("---\nname: unity-asset\n")
                || SKILL_MD.starts_with("---\r\nname: unity-asset\r\n")
        );
    }

    #[test]
    fn install_writes_and_is_idempotent() {
        let temp = tempfile::tempdir().unwrap();
        let dest = resolve_destination(SkillTarget::Agents, false, Some(temp.path())).unwrap();
        assert_eq!(dest, temp.path().join("unity-asset").join("SKILL.md"));
        assert_eq!(install_to(&dest).unwrap(), "installed");
        assert_eq!(fs::read_to_string(&dest).unwrap(), SKILL_MD);
        assert_eq!(install_to(&dest).unwrap(), "unchanged");
        fs::write(&dest, "stale").unwrap();
        assert_eq!(install_to(&dest).unwrap(), "updated");
        assert_eq!(fs::read_to_string(&dest).unwrap(), SKILL_MD);
    }

    #[test]
    fn clap_parses_skill_install_and_print() {
        use clap::Parser;
        assert!(crate::cli::Cli::try_parse_from(["unity-asset", "skill", "install"]).is_ok());
        assert!(
            crate::cli::Cli::try_parse_from([
                "unity-asset",
                "skill",
                "install",
                "--local",
                "--target",
                "claude",
            ])
            .is_ok()
        );
        assert!(crate::cli::Cli::try_parse_from(["unity-asset", "skill", "print"]).is_ok());
    }
}
