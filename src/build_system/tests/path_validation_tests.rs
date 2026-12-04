//! Entry path spelling shared by the command frontends.

use super::normalize_entry_path;

#[test]
fn omitted_entry_path_defaults_without_trimming_nonempty_paths() {
    for path in ["", "  ", "\t\n"] {
        assert_eq!(normalize_entry_path(path), ".");
    }
    for path in ["file.moth", " file.moth ", " . "] {
        assert_eq!(normalize_entry_path(path), path);
    }
}
