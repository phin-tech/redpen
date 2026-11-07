//! The `redpen` command on the PATH: a link to the app's own binary, which answers as the command line when it's run
//! with one of its words (`redpen poll`, `redpen notes .`). A link, not a copy, so an update to the app updates it.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// What the command is called, and the link to it.
pub const NAME: &str = "redpen";

/// Where the link goes when none is asked for: a folder of the user's own, which needs no administrator to write to.
pub fn default_folder(home: &Path) -> PathBuf {
    home.join(".local/bin")
}

/// How linking went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Linked {
    /// A new link.
    Made,
    /// The link was there already, to this binary.
    Already,
    /// A link to another binary, such as another copy of the app, now points at this one.
    Moved(PathBuf),
}

#[derive(Debug, thiserror::Error)]
pub enum CliError {
    #[error("{} is a file, not a link, so it's left as it is. Move it away to install the command there.", .0.display())]
    NotALink(PathBuf),
    #[error(
        "macOS is running Red Pen from a temporary copy, which goes away. Move Red Pen to Applications, open it from there, and install the command again."
    )]
    Translocated,
    #[error("the link couldn't be made at {}: {source}", .path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

/// What `redpen` in `folder` runs, if it's a link there.
pub fn linked(folder: &Path) -> Option<PathBuf> {
    fs::read_link(folder.join(NAME)).ok()
}

/// Links `redpen` in `folder` to `binary`, making the folder if need be. A link already there is pointed at `binary`;
/// anything else of that name is left alone.
pub fn link(binary: &Path, folder: &Path) -> Result<Linked, CliError> {
    // An app opened from Downloads runs from a randomised read-only copy; a link to it would break once it's moved.
    if binary
        .components()
        .any(|part| part.as_os_str() == "AppTranslocation")
    {
        return Err(CliError::Translocated);
    }
    let path = folder.join(NAME);
    let io = |source| CliError::Io {
        path: path.clone(),
        source,
    };
    fs::create_dir_all(folder).map_err(io)?;
    let was = match fs::symlink_metadata(&path) {
        Ok(meta) if meta.file_type().is_symlink() => fs::read_link(&path).ok(),
        Ok(_) => return Err(CliError::NotALink(path)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(io(error)),
    };
    if was.as_deref() == Some(binary) {
        return Ok(Linked::Already);
    }
    // Made beside it and renamed over it, so there's never a moment with no command.
    let fresh = folder.join(format!(".{NAME}.{}.link", std::process::id()));
    let _ = fs::remove_file(&fresh);
    std::os::unix::fs::symlink(binary, &fresh).map_err(io)?;
    fs::rename(&fresh, &path).map_err(|error| {
        let _ = fs::remove_file(&fresh);
        io(error)
    })?;
    Ok(match was {
        Some(was) => Linked::Moved(was),
        None => Linked::Made,
    })
}

/// Whether `folder` is one of the folders in `path`, a PATH as a shell has it.
pub fn on_path(folder: &Path, path: &str) -> bool {
    std::env::split_paths(path).any(|each| each == folder)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use super::{CliError, Linked, link, linked, on_path};

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("redpen-cli-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        folder
    }

    #[test]
    fn the_command_is_linked_to_the_app_and_moved_to_another_copy_of_it() {
        let bin = folder("link").join("bin");
        let app = Path::new("/Applications/Red Pen.app/Contents/MacOS/redpen");
        assert_eq!(linked(&bin), None);
        assert_eq!(link(app, &bin).unwrap(), Linked::Made);
        assert_eq!(linked(&bin).as_deref(), Some(app));
        assert_eq!(link(app, &bin).unwrap(), Linked::Already);
        let other = Path::new("/Users/sam/src/redpen/target/debug/redpen");
        assert_eq!(link(other, &bin).unwrap(), Linked::Moved(app.to_path_buf()));
        assert_eq!(linked(&bin).as_deref(), Some(other));
        // Nothing left over from making it.
        assert_eq!(fs::read_dir(&bin).unwrap().count(), 1);
    }

    #[test]
    fn a_file_of_the_same_name_is_left_alone() {
        let bin = folder("file");
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("redpen"), "#!/bin/sh\n").unwrap();
        let app = Path::new("/Applications/Red Pen.app/Contents/MacOS/redpen");
        assert!(matches!(link(app, &bin), Err(CliError::NotALink(_))));
        assert_eq!(
            fs::read_to_string(bin.join("redpen")).unwrap(),
            "#!/bin/sh\n"
        );
    }

    #[test]
    fn an_app_run_from_a_temporary_copy_is_not_linked() {
        let app = Path::new(
            "/private/var/folders/x/AppTranslocation/1234/d/Red Pen.app/Contents/MacOS/redpen",
        );
        assert!(matches!(
            link(app, &folder("moved")),
            Err(CliError::Translocated)
        ));
    }

    #[test]
    fn a_folder_is_on_the_path_only_as_itself() {
        let bin = Path::new("/Users/sam/.local/bin");
        assert!(on_path(bin, "/usr/bin:/Users/sam/.local/bin:/bin"));
        assert!(!on_path(bin, "/usr/bin:/Users/sam/.local/bin/x"));
    }
}
