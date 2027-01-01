//! The file `.env` beside the program, with the user's Bungie API key. Nothing
//! here says what is in it, not even in an error.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use limiter_model::Secret;

const NAME: &str = "BUNGIE_API_KEY";
/// How much of the file is read.
const MAX_SIZE: u64 = 64 * 1024;

/// `None` if there is no file, or no usable key in it.
pub fn bungie_key(app: &Path) -> Option<Secret> {
    let mut bytes = Vec::new();
    let file = File::open(app.join(".env")).ok()?;
    file.take(MAX_SIZE).read_to_end(&mut bytes).ok()?;
    limiter_bungie::parse_key(value(&String::from_utf8_lossy(&bytes))?)
}

/// What [`NAME`] is set to. The last line counts.
fn value(text: &str) -> Option<&str> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let set = |line: &'_ str| -> bool {
        let name = line.split_once('=').map(|(name, _)| name.trim());
        name == Some(NAME)
    };
    let line = text.lines().rfind(|line| set(line))?;
    let value = line.split_once('=')?.1.trim();
    for quote in ['"', '\''] {
        if let Some(rest) = value.strip_prefix(quote) {
            return rest.split_once(quote).map(|(value, _)| value);
        }
    }
    // A comment after the value.
    value.split('#').next().map(str::trim)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "0123456789abcdef0123456789abcdef";

    fn read(text: &str) -> Option<String> {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".env"), text).unwrap();
        bungie_key(dir.path()).map(|key| key.expose().to_owned())
    }

    #[test]
    fn the_key_is_found_however_the_line_is_written() {
        for text in [
            format!("BUNGIE_API_KEY={KEY}"),
            format!("BUNGIE_API_KEY={KEY}\n"),
            format!("\u{feff}BUNGIE_API_KEY={KEY}\r\n"),
            format!("# a comment\r\n\r\nOTHER=1\r\n  BUNGIE_API_KEY = {KEY}  \r\nLAST=x\r\n"),
            format!("BUNGIE_API_KEY=\"{KEY}\""),
            format!("BUNGIE_API_KEY = '{KEY}' # mine"),
            format!("BUNGIE_API_KEY={KEY} # mine"),
            format!("BUNGIE_API_KEY=\nBUNGIE_API_KEY={KEY}\n#BUNGIE_API_KEY=old"),
        ] {
            assert_eq!(read(&text).as_deref(), Some(KEY), "{text:?}");
        }
    }

    #[test]
    fn without_a_usable_key_there_is_none() {
        for text in [
            String::new(),
            "BUNGIE_API_KEY".into(),
            "BUNGIE_API_KEY=".into(),
            "BUNGIE_API_KEY=\"\"".into(),
            "BUNGIE_API_KEY=too-short".into(),
            format!("# BUNGIE_API_KEY={KEY}"),
            format!("MY_BUNGIE_API_KEY={KEY}"),
            format!("BUNGIE_API_KEY=\"{KEY}"),
            format!("BUNGIE_API_KEY={KEY}\r\nX-Other: 1").replace("\r\nX", "-X"),
        ] {
            assert_eq!(read(&text), None, "{text:?}");
        }
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(bungie_key(dir.path()), None, "no file");
        std::fs::create_dir(dir.path().join(".env")).unwrap();
        assert_eq!(bungie_key(dir.path()), None, "a folder");
    }

    /// The one that is handed out has no key in it.
    #[test]
    fn the_example_is_read_as_having_no_key() {
        let example = include_str!("../../../.env.example");
        assert_eq!(value(example), Some(""));
        let filled = example.replace("BUNGIE_API_KEY=", &format!("BUNGIE_API_KEY={KEY}"));
        assert_eq!(read(&filled).as_deref(), Some(KEY));
    }
}
