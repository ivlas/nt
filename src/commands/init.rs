use std::fs;
use std::io::{self, Write};
use std::path::Path;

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
            let skill_path = app.skills_dir()?.join("nt").join("SKILL.md");
            let outcome = install_skill_at(&skill_path)?;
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

fn install_skill_at(skill_path: &Path) -> Result<SkillInstallOutcome> {
    match fs::symlink_metadata(skill_path) {
        Ok(_) => return Ok(SkillInstallOutcome::AlreadyInstalled),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(NtError::path_io("inspect skill path", skill_path, error)),
    }

    let skill_dir = skill_path.parent().ok_or(NtError::InvalidDatabasePath)?;
    fs::create_dir_all(skill_dir)
        .map_err(|error| NtError::path_io("create skills directory", skill_dir, error))?;

    let mut temporary = tempfile::NamedTempFile::new_in(skill_dir)
        .map_err(|error| NtError::path_io("create temporary skill file in", skill_dir, error))?;
    temporary
        .write_all(NT_SKILL.as_bytes())
        .and_then(|()| temporary.flush())
        .map_err(|error| NtError::path_io("write temporary skill file", temporary.path(), error))?;

    match temporary.persist_noclobber(skill_path) {
        Ok(_) => Ok(SkillInstallOutcome::Installed),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
            Ok(SkillInstallOutcome::AlreadyInstalled)
        }
        Err(error) => Err(NtError::path_io(
            "install skill file",
            skill_path,
            error.error,
        )),
    }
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
            install_skill_at(&skill_path).unwrap(),
            SkillInstallOutcome::Installed
        );
        assert_eq!(fs::read_to_string(&skill_path).unwrap(), NT_SKILL);

        fs::write(&skill_path, "custom user skill").unwrap();
        assert_eq!(
            install_skill_at(&skill_path).unwrap(),
            SkillInstallOutcome::AlreadyInstalled
        );
        assert_eq!(
            fs::read_to_string(&skill_path).unwrap(),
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
                let skill_path = skill_path.clone();
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    install_skill_at(&skill_path)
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
