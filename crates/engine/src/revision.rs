//! Reads commits through Git. The checkout, the branches and the Git index stay as they are.
use anyhow::{Context, Result, ensure};
use std::{
    path::Path,
    process::{Command, Stdio},
};
use tempfile::TempDir;

fn git(root: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .context("start git")?;
    ensure!(
        out.status.success(),
        "git {}: {}",
        args[0],
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(String::from_utf8(out.stdout)?.trim_end().to_owned())
}

pub(super) fn commit(root: &Path, revision: &str) -> Result<String> {
    let name = format!("{revision}^{{commit}}");
    git(root, &["rev-parse", "--verify", "--end-of-options", &name])
        .with_context(|| format!("unknown revision {revision}"))
}

pub(super) fn common_ancestor(root: &Path, a: &str, b: &str) -> Result<String> {
    git(root, &["merge-base", a, b]).context("the revisions have no common ancestor")
}

/// Write `app/` and `lib/` of a commit to a temporary directory.
pub(super) fn export(root: &Path, commit: &str) -> Result<TempDir> {
    let listed = git(root, &["ls-tree", "--name-only", commit, "app", "lib"])?;
    ensure!(!listed.is_empty(), "no app/ or lib/ in commit {commit}");
    let dir = tempfile::tempdir()?;
    let mut archive = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["archive", "--format=tar", commit, "--"])
        .args(listed.lines())
        .stdout(Stdio::piped())
        .spawn()
        .context("start git archive")?;
    let tar = Command::new("tar")
        .args(["-xf", "-", "-C"])
        .arg(dir.path())
        .stdin(archive.stdout.take().context("git archive output")?)
        .status()
        .context("start tar")?;
    ensure!(
        archive.wait()?.success() && tar.success(),
        "cannot export commit {commit}"
    );
    Ok(dir)
}
