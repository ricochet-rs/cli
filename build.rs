use std::{path::PathBuf, process::Command};

fn main() {
    set_git_hash();
}

fn run_stdout(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout)
        .ok()
        .map(|s| s.trim().to_string())
}

fn set_git_hash() {
    let git_hash = run_stdout("git", &["rev-parse", "--short", "HEAD"]).unwrap_or_default();

    let has_tag = Command::new("git")
        .args(["describe", "--exact-match", "--tags", "HEAD"])
        .output()
        .is_ok_and(|output| output.status.success());

    let build_date = run_stdout("date", &["+%Y-%m-%d"]).unwrap_or_default();

    println!("cargo:rustc-env=GIT_HASH={git_hash}");
    println!("cargo:rustc-env=HAS_GIT_TAG={has_tag}");
    println!("cargo:rustc-env=BUILD_DATE={build_date}");

    // Emit rerun-if-changed only for paths that exist, because `.git` is a file in worktrees.
    let mut watched = false;
    if let Some(git_dir) = run_stdout("git", &["rev-parse", "--git-dir"]) {
        let head = PathBuf::from(&git_dir).join("HEAD");
        if head.exists() {
            println!("cargo:rerun-if-changed={}", head.display());
            watched = true;
            if let Ok(contents) = std::fs::read_to_string(&head)
                && let Some(reference) = contents.trim().strip_prefix("ref: ")
            {
                let ref_path = PathBuf::from(&git_dir).join(reference);
                if ref_path.exists() {
                    println!("cargo:rerun-if-changed={}", ref_path.display());
                } else if let Some(common_dir) =
                    run_stdout("git", &["rev-parse", "--git-common-dir"])
                {
                    let common_ref = PathBuf::from(&common_dir).join(reference);
                    if common_ref.exists() {
                        println!("cargo:rerun-if-changed={}", common_ref.display());
                    }
                }
            }
        }
    }
    if let Some(common_dir) = run_stdout("git", &["rev-parse", "--git-common-dir"]) {
        let common = PathBuf::from(common_dir);
        for candidate in [common.join("refs/tags"), common.join("packed-refs")] {
            if candidate.exists() {
                println!("cargo:rerun-if-changed={}", candidate.display());
                watched = true;
            }
        }
    }
    if !watched {
        println!("cargo:rerun-if-changed=build.rs");
    }
}
