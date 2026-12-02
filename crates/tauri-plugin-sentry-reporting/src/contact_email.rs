//! Where the user said they can be reached. Kept by this crate so that every
//! report they send can carry it, a crash stored by the panic hook included.
//! It is never logged, and never redacted: it goes on a report after
//! redaction has run.

use std::io::ErrorKind;
use std::path::Path;

use crate::state::Sentry;

const FILE_NAME: &str = "contact-email";

pub fn load(data_dir: &Path) -> Option<String> {
    std::fs::read_to_string(data_dir.join(FILE_NAME))
        .ok()
        .filter(|email| !email.is_empty())
}

/// `None` forgets it.
pub fn save(data_dir: &Path, email: Option<&str>) -> std::io::Result<()> {
    let path = data_dir.join(FILE_NAME);
    match email {
        Some(email) => std::fs::write(path, email),
        None => match std::fs::remove_file(path) {
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
            removed => removed,
        },
    }
}

#[tauri::command]
pub(crate) async fn set_contact_email(
    state: Sentry<'_>,
    email: Option<String>,
) -> Result<(), String> {
    save(&state.data_dir, email.as_deref()).map_err(|err| err.to_string())?;
    *state.contact_email.write().map_err(|err| err.to_string())? = email;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::testing::plugin;

    #[test]
    fn a_saved_contact_email_is_there_for_the_next_launch() {
        let dir = tempfile::tempdir().unwrap();

        save(dir.path(), Some("me@example.org")).unwrap();

        assert_eq!(load(dir.path()).as_deref(), Some("me@example.org"));
        assert_eq!(
            plugin(dir.path()).contact_email().as_deref(),
            Some("me@example.org")
        );
    }

    #[test]
    fn a_forgotten_contact_email_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        save(dir.path(), Some("me@example.org")).unwrap();

        save(dir.path(), None).unwrap();
        save(dir.path(), None).unwrap();

        assert_eq!(load(dir.path()), None);
        assert_eq!(plugin(dir.path()).contact_email(), None);
    }
}
