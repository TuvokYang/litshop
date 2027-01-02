//! Browser data retirement is distinct from closing the native host.
//! Only a confirmed host close admits deletion of its private profile.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ProfileRetirement {
    NoProfile,
    Removed,
    DeletionUnconfirmed,
    HostTeardownUnconfirmed,
}

pub(super) fn retire_profile<T>(
    profile: Option<T>,
    host_closed: bool,
    remove: impl FnOnce(T) -> std::io::Result<()>,
    retain: impl FnOnce(T),
) -> ProfileRetirement {
    let Some(profile) = profile else {
        return ProfileRetirement::NoProfile;
    };
    if !host_closed {
        retain(profile);
        return ProfileRetirement::HostTeardownUnconfirmed;
    }
    if remove(profile).is_ok() {
        ProfileRetirement::Removed
    } else {
        ProfileRetirement::DeletionUnconfirmed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, io};

    #[test]
    fn confirmed_close_removes_only_the_owned_profile() {
        let root = tempfile::tempdir().unwrap();
        let profile = tempfile::tempdir_in(root.path()).unwrap();
        let path = profile.path().to_owned();
        let archive = root.path().join("conversation.sqlite");
        let artifact = root.path().join("artifact.md");
        std::fs::write(&archive, b"retained conversation").unwrap();
        std::fs::write(&artifact, b"retained result").unwrap();
        std::fs::write(path.join("temporary-browser-cache"), b"scratch").unwrap();
        assert_eq!(retire_profile(Some(profile), true, tempfile::TempDir::close,
            |_| panic!("confirmed host must not quarantine")), ProfileRetirement::Removed);
        assert!(!path.exists());
        assert_eq!(std::fs::read(archive).unwrap(), b"retained conversation");
        assert_eq!(std::fs::read(artifact).unwrap(), b"retained result");
    }

    #[test]
    fn deletion_error_does_not_become_a_cleanup_success() {
        assert_eq!(retire_profile(Some(()), true,
            |_| Err(io::Error::from(io::ErrorKind::PermissionDenied)),
            |_| panic!("confirmed host must not use uncertain host path")),
            ProfileRetirement::DeletionUnconfirmed);
    }

    #[test]
    fn uncertain_host_keeps_profile_without_attempting_delete() {
        let retained = Cell::new(false);
        assert_eq!(retire_profile(Some(()), false,
            |_| panic!("live or uncertain host must not delete"),
            |_| retained.set(true)), ProfileRetirement::HostTeardownUnconfirmed);
        assert!(retained.get());
    }

    #[test]
    fn repeated_retirement_without_profile_does_not_delete() {
        assert_eq!(retire_profile(None::<()>, true,
            |_| panic!("no profile"), |_| panic!("no profile")),
            ProfileRetirement::NoProfile);
    }
}
