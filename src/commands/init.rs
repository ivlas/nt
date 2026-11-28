use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::cli::InitTarget;
use crate::error::{NtError, Result};
use crate::schema::{self, InitOutcome};

use super::{App, write_commit_output};

const NT_SKILL: &str = include_str!("../../skills/nt/SKILL.md");

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SkillInstallOutcome {
    Installed,
    AlreadyInstalled,
}

pub(super) fn init(app: &mut App<'_>, target: Option<InitTarget>) -> Result<()> {
    match target {
        None => {
            let message = match schema::initialize_at(app.database_path()?)? {
                InitOutcome::Initialized => "initialized",
                InitOutcome::AlreadyInitialized => "already initialized",
            };
            write_commit_output(app.output, format_args!("{message}\n"))?;
            Ok(())
        }
        Some(InitTarget::Skills) => {
            let skills_dir = app.skills_dir()?;
            let home = skills_dir
                .parent()
                .and_then(Path::parent)
                .ok_or(NtError::HomeNotFound)?;
            let skill_path = skills_dir.join("nt").join("SKILL.md");
            let outcome = install_skill_at(home)?;
            let verb = match outcome {
                SkillInstallOutcome::Installed => "installed",
                SkillInstallOutcome::AlreadyInstalled => "already installed",
            };
            write_commit_output(
                app.output,
                format_args!("{verb} {}\n", skill_path.display()),
            )?;
            Ok(())
        }
    }
}

fn install_skill_at(home: &Path) -> Result<SkillInstallOutcome> {
    let skill_dir = ensure_skill_directory(home)?;
    let skill_path = skill_dir.join("SKILL.md");
    if regular_skill_file_exists(&skill_path)? {
        return Ok(SkillInstallOutcome::AlreadyInstalled);
    }

    let mut temporary = tempfile::NamedTempFile::new_in(&skill_dir)
        .map_err(|error| NtError::path_io("create temporary skill file in", &skill_dir, error))?;
    temporary
        .write_all(NT_SKILL.as_bytes())
        .and_then(|()| temporary.flush())
        .map_err(|error| NtError::path_io("write temporary skill file", temporary.path(), error))?;

    match temporary.persist_noclobber(&skill_path) {
        Ok(_) => Ok(SkillInstallOutcome::Installed),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
            if regular_skill_file_exists(&skill_path)? {
                Ok(SkillInstallOutcome::AlreadyInstalled)
            } else {
                Err(NtError::path_io(
                    "install skill file",
                    &skill_path,
                    error.error,
                ))
            }
        }
        Err(error) => Err(NtError::path_io(
            "install skill file",
            &skill_path,
            error.error,
        )),
    }
}

fn ensure_skill_directory(home: &Path) -> Result<PathBuf> {
    let mut directory = home.to_path_buf();
    for component in [".agents", "skills", "nt"] {
        directory.push(component);
        ensure_directory(&directory)?;
    }
    Ok(directory)
}

fn ensure_directory(directory: &Path) -> Result<()> {
    match fs::symlink_metadata(directory) {
        Ok(metadata) => validate_directory(directory, &metadata),
        Err(error) if error.kind() == io::ErrorKind::NotFound => match fs::create_dir(directory) {
            Ok(()) => inspect_directory(directory),
            Err(create_error) if create_error.kind() == io::ErrorKind::AlreadyExists => {
                inspect_directory(directory)
            }
            Err(create_error) => Err(NtError::path_io(
                "create skills directory",
                directory,
                create_error,
            )),
        },
        Err(error) => Err(NtError::path_io(
            "inspect skills directory",
            directory,
            error,
        )),
    }
}

fn inspect_directory(directory: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(directory)
        .map_err(|error| NtError::path_io("inspect skills directory", directory, error))?;
    validate_directory(directory, &metadata)
}

fn validate_directory(directory: &Path, metadata: &fs::Metadata) -> Result<()> {
    if metadata.is_dir() && !is_link_or_reparse_point(metadata) {
        Ok(())
    } else {
        Err(NtError::path_io(
            "inspect skills directory",
            directory,
            io::Error::new(
                io::ErrorKind::InvalidData,
                "skill directory must be a directory and not a link or reparse point",
            ),
        ))
    }
}

fn regular_skill_file_exists(skill_path: &Path) -> Result<bool> {
    match fs::symlink_metadata(skill_path) {
        Ok(metadata) if metadata.is_file() && !is_link_or_reparse_point(&metadata) => Ok(true),
        Ok(_) => Err(invalid_skill_file(skill_path)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(NtError::path_io("inspect skill path", skill_path, error)),
    }
}

fn invalid_skill_file(skill_path: &Path) -> NtError {
    NtError::path_io(
        "inspect skill path",
        skill_path,
        io::Error::new(
            io::ErrorKind::InvalidData,
            "skill path must be a regular file and not a link or reparse point",
        ),
    )
}

fn is_link_or_reparse_point(metadata: &fs::Metadata) -> bool {
    metadata.file_type().is_symlink() || is_reparse_point(metadata)
}

#[cfg(windows)]
fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_reparse_point(_metadata: &fs::Metadata) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::{Arc, Barrier};

    use super::{NT_SKILL, SkillInstallOutcome, install_skill_at};

    #[test]
    fn installs_skill_without_overwriting_existing_file() {
        let home = tempfile::tempdir().unwrap();
        let skill_path = home.path().join(".agents/skills/nt/SKILL.md");

        assert_eq!(
            install_skill_at(home.path()).unwrap(),
            SkillInstallOutcome::Installed
        );
        assert_eq!(fs::read_to_string(&skill_path).unwrap(), NT_SKILL);

        fs::write(&skill_path, "custom user skill").unwrap();
        assert_eq!(
            install_skill_at(home.path()).unwrap(),
            SkillInstallOutcome::AlreadyInstalled
        );
        assert_eq!(
            fs::read_to_string(&skill_path).unwrap(),
            "custom user skill"
        );
    }

    #[test]
    fn rejects_a_skill_directory_without_replacing_it() {
        let home = tempfile::tempdir().unwrap();
        let skill_path = home.path().join(".agents/skills/nt/SKILL.md");
        fs::create_dir_all(&skill_path).unwrap();

        assert_eq!(install_skill_at(home.path()).unwrap_err().exit_code(), 1);
        assert!(skill_path.is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_a_dangling_skill_symlink_without_replacing_it() {
        let home = tempfile::tempdir().unwrap();
        let skill_path = home.path().join(".agents/skills/nt/SKILL.md");
        fs::create_dir_all(skill_path.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(home.path().join("missing"), &skill_path).unwrap();

        assert_eq!(install_skill_at(home.path()).unwrap_err().exit_code(), 1);
        assert!(
            fs::symlink_metadata(&skill_path)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[cfg(unix)]
    #[test]
    fn rejects_a_linked_skill_file_without_touching_the_link_or_target() {
        let home = tempfile::tempdir().unwrap();
        let skill_path = home.path().join(".agents/skills/nt/SKILL.md");
        let target = home.path().join("custom-skill");
        fs::create_dir_all(skill_path.parent().unwrap()).unwrap();
        fs::write(&target, "custom user skill").unwrap();
        std::os::unix::fs::symlink(&target, &skill_path).unwrap();

        assert_eq!(install_skill_at(home.path()).unwrap_err().exit_code(), 1);
        assert_eq!(fs::read_link(&skill_path).unwrap(), target);
        assert_eq!(fs::read_to_string(target).unwrap(), "custom user skill");
    }

    #[cfg(unix)]
    #[test]
    fn rejects_a_linked_skill_directory_without_touching_the_link_or_target() {
        let home = tempfile::tempdir().unwrap();
        let skill_dir = home.path().join(".agents/skills/nt");
        let target = home.path().join("existing-skill");
        let target_skill = target.join("SKILL.md");
        fs::create_dir_all(skill_dir.parent().unwrap()).unwrap();
        fs::create_dir(&target).unwrap();
        fs::write(&target_skill, "custom user skill").unwrap();
        std::os::unix::fs::symlink(&target, &skill_dir).unwrap();

        assert_eq!(install_skill_at(home.path()).unwrap_err().exit_code(), 1);
        assert_eq!(fs::read_link(&skill_dir).unwrap(), target);
        assert_eq!(
            fs::read_to_string(target_skill).unwrap(),
            "custom user skill"
        );
    }

    #[cfg(windows)]
    #[test]
    fn rejects_a_junctioned_skill_directory_without_touching_the_link_or_target() {
        use std::process::{Command, Stdio};

        let home = tempfile::tempdir().unwrap();
        let skill_dir = home.path().join(".agents/skills/nt");
        let target = home.path().join("existing-skill");
        let target_skill = target.join("SKILL.md");
        fs::create_dir_all(skill_dir.parent().unwrap()).unwrap();
        fs::create_dir(&target).unwrap();
        fs::write(&target_skill, "custom user skill").unwrap();
        let created = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&skill_dir)
            .arg(&target)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success();
        if !created {
            eprintln!("skipping junction check: mklink /J is unavailable");
            return;
        }

        assert_eq!(install_skill_at(home.path()).unwrap_err().exit_code(), 1);
        let metadata = fs::symlink_metadata(&skill_dir).unwrap();
        assert!(super::is_reparse_point(&metadata));
        assert_eq!(
            fs::read_to_string(target_skill).unwrap(),
            "custom user skill"
        );
    }

    #[test]
    fn concurrent_skill_installers_preserve_the_winning_file() {
        let home = tempfile::tempdir().unwrap();
        let skill_path = home.path().join(".agents/skills/nt/SKILL.md");
        let barrier = Arc::new(Barrier::new(8));
        let handles = (0..8)
            .map(|_| {
                let home = home.path().to_path_buf();
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    install_skill_at(&home)
                })
            })
            .collect::<Vec<_>>();
        let outcomes = handles
            .into_iter()
            .map(|handle| handle.join().unwrap().unwrap())
            .collect::<Vec<_>>();

        assert_eq!(
            outcomes
                .iter()
                .filter(|outcome| **outcome == SkillInstallOutcome::Installed)
                .count(),
            1
        );
        assert_eq!(
            outcomes
                .iter()
                .filter(|outcome| **outcome == SkillInstallOutcome::AlreadyInstalled)
                .count(),
            7
        );
        assert_eq!(fs::read_to_string(&skill_path).unwrap(), NT_SKILL);
    }
}
