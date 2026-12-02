use std::io::{self, Write};
use std::path::Path;

/// Write user content without exposing an empty or partial file with broader permissions.
/// The caller owns the path until the editor closes or the clipboard image is no longer needed.
pub(super) fn write_private_file(
    dir: &Path,
    prefix: &str,
    extension: &str,
    bytes: &[u8],
) -> io::Result<tempfile::TempPath> {
    let mut file = tempfile::Builder::new()
        .prefix(prefix)
        .suffix(&format!(".{extension}"))
        .tempfile_in(dir)?;
    file.write_all(bytes)?;
    Ok(file.into_temp_path())
}
