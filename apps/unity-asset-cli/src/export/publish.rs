use super::Artifact;
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

fn stage(path: &Path, data: &[u8]) -> Result<NamedTempFile> {
    let dir = path.parent().context("missing output directory")?;
    fs::create_dir_all(dir)?;
    ensure!(
        !dir.is_symlink() && !path.is_symlink(),
        "refusing symlink output"
    );
    let mut temp = NamedTempFile::new_in(dir)?;
    temp.write_all(data)?;
    Ok(temp)
}

pub(super) fn single(path: &Path, data: &[u8], replace: bool) -> Result<()> {
    let temp = stage(path, data)?;
    if replace {
        temp.persist(path)?;
    } else {
        temp.persist_noclobber(path)?;
    }
    Ok(())
}

pub(super) fn stale_textures(path: &Path, artifact: &Artifact) -> Result<Vec<PathBuf>> {
    let mtl = path.with_file_name("renderer.mtl");
    if artifact.related.is_empty() || !mtl.is_file() || mtl.is_symlink() {
        return Ok(Vec::new());
    }
    let mut stale = std::collections::BTreeSet::new();
    for line in fs::read_to_string(&mtl)?.lines() {
        if let Some(("map_Kd" | "map_bump" | "map_Ks", name)) = line.split_once(' ')
            && is_texture(name)
            && !artifact.related.contains_key(name)
        {
            let file = path.with_file_name(name);
            if file.is_file() && !file.is_symlink() {
                stale.insert(file);
            }
        }
    }
    Ok(stale.into_iter().collect())
}

pub(super) fn artifact(
    path: &Path,
    artifact: Artifact,
    replace: bool,
    stale: Vec<PathBuf>,
) -> Result<()> {
    if artifact.related.is_empty() {
        return single(path, &artifact.data, replace);
    }
    let dir = path.parent().context("missing renderer directory")?;
    ensure!(
        !dir.parent().is_some_and(Path::is_symlink),
        "refusing symlink output"
    );
    let mut staged = Vec::new();
    for (name, data) in &artifact.related {
        let target = dir.join(name);
        let temp = stage(&target, data)?;
        staged.push((target, temp));
    }
    staged.push((path.to_owned(), stage(path, &artifact.data)?));
    install(dir, staged, replace)?;
    for file in stale {
        fs::remove_file(file)?;
    }
    Ok(())
}

fn is_texture(name: &str) -> bool {
    let Some(id) = name
        .strip_prefix("texture_")
        .and_then(|id| id.strip_suffix(".png"))
    else {
        return false;
    };
    let mut parts = id.split('_');
    parts.next().and_then(|s| s.parse::<usize>().ok()).is_some()
        && parts.next().and_then(|s| s.parse::<usize>().ok()).is_some()
        && parts.next().and_then(|s| s.parse::<i64>().ok()).is_some()
        && parts.next().is_none()
}

fn install(dir: &Path, staged: Vec<(PathBuf, NamedTempFile)>, replace: bool) -> Result<()> {
    let backups = tempfile::tempdir_in(dir)?;
    let mut replaced = Vec::new();
    let mut installed = Vec::new();
    let result = (|| -> Result<()> {
        for (target, temp) in staged {
            if replace && target.try_exists()? {
                ensure!(
                    target.is_file() && !target.is_symlink(),
                    "invalid renderer target"
                );
                let backup = backups.path().join(target.file_name().unwrap());
                fs::rename(&target, &backup)?;
                replaced.push((backup, target.clone()));
            }
            temp.persist_noclobber(&target)?;
            installed.push(target);
        }
        Ok(())
    })();
    if let Err(error) = result {
        let mut failures = Vec::new();
        for file in installed.into_iter().rev() {
            if let Err(err) = fs::remove_file(file) {
                failures.push(err);
            }
        }
        for (backup, target) in replaced.into_iter().rev() {
            if let Err(err) = fs::rename(backup, target) {
                failures.push(err);
            }
        }
        if !failures.is_empty() {
            return Err(error.context(format!(
                "rollback failed: {failures:?}, backups at {}",
                backups.keep().display()
            )));
        }
        return Err(error);
    }
    Ok(())
}

#[test]
fn failed_renderer_install_restores_previous_files() -> Result<()> {
    let root = tempfile::tempdir()?;
    let existing = root.path().join("renderer.mtl");
    let new = root.path().join("texture_0_0_1.png");
    let blocked = root.path().join("renderer.obj");
    fs::write(&existing, b"old")?;
    fs::create_dir(&blocked)?;
    let files = [&existing, &new, &blocked]
        .into_iter()
        .map(|path| Ok((path.clone(), stage(path, b"new")?)))
        .collect::<Result<_>>()?;
    assert!(install(root.path(), files, true).is_err());
    assert_eq!(fs::read(existing)?, b"old");
    assert!(!new.exists());
    assert_eq!(fs::read_dir(root.path())?.count(), 2);
    Ok(())
}
