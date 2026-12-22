// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! What an exported file is, for policies (ADR-033). Read from the file itself, not from what
//! the engine says it wrote.

use media_policy::Facts;
use media_policy::expr::Value;
use std::io::Read;
use std::path::Path;

/// The facts [`facts`] reports for every export: what a condition may name after `output.`.
pub const FACTS: &[&str] = &["bytes", "format", "height", "width"];

/// The start of a stub file (`abyss_hadal_port_stub::FILE_MAGIC`).
const STUB_MAGIC: &[u8; 4] = b"HSTB";

/// Reads an export's facts. Stub files are all `file.export` writes so far; any other file is an
/// error, so an export nobody can read never passes a policy.
pub fn facts(path: &Path) -> Result<Facts, String> {
    let err = |e: std::io::Error| format!("{e}");
    let f = std::fs::File::open(path).map_err(err)?;
    let bytes = f.metadata().map_err(err)?.len();
    let mut head = Vec::with_capacity(12);
    f.take(12).read_to_end(&mut head).map_err(err)?;
    let (true, Some(size)) = (head.starts_with(STUB_MAGIC), head.get(4..12)) else {
        return Err("policies can only check stub files (.hstb) so far".into());
    };
    let number = |b: &[u8]| Value::Number(u32::from_le_bytes(b.try_into().expect("4 bytes")).into());
    Ok(Facts::from([
        ("bytes".to_string(), Value::Number(bytes as f64)),
        ("format".to_string(), Value::Str("hstb".into())),
        ("height".to_string(), number(&size[4..])),
        ("width".to_string(), number(&size[..4])),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_stub_files_and_refuses_the_rest() {
        assert_eq!(STUB_MAGIC, &abyss_hadal_port_stub::FILE_MAGIC);
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a");
        let mut b = STUB_MAGIC.to_vec();
        b.extend(3u32.to_le_bytes());
        b.extend(2u32.to_le_bytes());
        b.extend([0; 24]);
        std::fs::write(&p, &b).unwrap();
        let got = facts(&p).unwrap();
        assert_eq!(got.keys().map(String::as_str).collect::<Vec<_>>(), FACTS);
        assert_eq!((&got["width"], &got["height"], &got["bytes"]), (&Value::Number(3.0), &Value::Number(2.0), &Value::Number(36.0)));
        for other in [&b[..11], b"\x89PNG\r\n\x1a\n0000000", b""] {
            std::fs::write(&p, other).unwrap();
            assert!(facts(&p).unwrap_err().contains("only check stub files"));
        }
        assert!(facts(&dir.path().join("none")).is_err());
    }
}
