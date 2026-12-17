use crate::runtime::redact_log;
use serde::Serialize;
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

const WINDOW: u64 = 512 * 1024;

#[derive(Default, Serialize)]
pub struct LogChunk {
    offset: u64,
    reset: bool,
    text: String,
}

#[derive(Default)]
struct Cursor {
    offset: u64,
    created: Option<SystemTime>,
    suffix: Vec<u8>,
}

impl Cursor {
    fn at(file: &mut File, offset: u64) -> io::Result<Self> {
        let mut suffix = vec![0; offset.min(64) as usize];
        file.seek(SeekFrom::Start(offset - suffix.len() as u64))?;
        file.read_exact(&mut suffix)?;
        Ok(Self {
            offset,
            created: file.metadata()?.created().ok(),
            suffix,
        })
    }
}

pub(super) struct GameLog {
    path: PathBuf,
    secrets: Arc<Vec<String>>,
    start: u64,
    cursor: Cursor,
}

fn open(path: &Path) -> io::Result<File> {
    if !path.symlink_metadata()?.is_file() {
        return Err(io::Error::other("Expected a regular game log file"));
    }
    File::open(path)
}

impl GameLog {
    pub fn new(path: PathBuf, secrets: Arc<Vec<String>>) -> Self {
        let cursor = open(&path)
            .and_then(|mut file| {
                let end = file.metadata()?.len();
                Cursor::at(&mut file, end)
            })
            .unwrap_or_default();
        Self {
            path,
            secrets,
            start: cursor.offset,
            cursor,
        }
    }

    pub fn read(&mut self, after: Option<u64>) -> io::Result<LogChunk> {
        let mut file = match open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(LogChunk {
                    offset: self.cursor.offset,
                    ..LogChunk::default()
                });
            }
            Err(error) => return Err(error),
        };
        let end = file.metadata()?.len();
        let previous = &self.cursor;
        let rotated = previous.offset > end
            || (previous.offset != 0 && {
                let current = Cursor::at(&mut file, previous.offset)?;
                current.created != previous.created || current.suffix != previous.suffix
            });
        if rotated {
            self.start = 0;
        }
        let reset = rotated || after != Some(previous.offset);
        let from = if reset { self.start } else { previous.offset };
        if !reset && from == end {
            return Ok(LogChunk {
                offset: from,
                ..LogChunk::default()
            });
        }
        let begin = from.max(end.saturating_sub(WINDOW));
        file.seek(SeekFrom::Start(begin))?;
        let mut bytes = Vec::new();
        (&mut file).take(end - begin).read_to_end(&mut bytes)?;
        let first = if begin > from {
            bytes
                .iter()
                .position(|byte| *byte == b'\n')
                .map_or(0, |index| index + 1)
        } else {
            0
        };
        let complete = bytes
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |index| index + 1);
        let offset = if complete == 0 {
            from
        } else {
            begin + complete as u64
        };
        self.cursor = Cursor::at(&mut file, offset)?;
        let text = String::from_utf8_lossy(&bytes[first..complete]).into_owned();
        Ok(LogChunk {
            offset,
            reset: reset || begin > from,
            text: redact_log(text, &self.secrets),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Write};

    #[test]
    fn follows_complete_lines_across_creation_appends_and_reopening() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("latest.log");
        let mut log = GameLog::new(path.clone(), Arc::new(vec!["private".into()]));
        assert!(log.read(None)?.text.is_empty());
        let mut file = File::create(path)?;
        file.write_all(b"first\r\npriv")?;
        let first = log.read(Some(0))?;
        assert_eq!(first.text, "first\r\n");
        assert!(log.read(Some(first.offset))?.text.is_empty());
        writeln!(file, "ate 雪")?;
        let next = log.read(Some(first.offset))?;
        assert!(!next.reset);
        assert_eq!(next.text, "[REDACTED] 雪\n");
        assert_eq!(log.read(None)?.text, "first\r\n[REDACTED] 雪\n");
        Ok(())
    }

    #[test]
    fn skips_previous_game_and_recovers_from_rotation_and_truncation() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("latest.log");
        fs::write(&path, "old\n")?;
        let mut log = GameLog::new(path.clone(), Arc::default());
        let old = log.read(None)?;
        assert!(old.text.is_empty());
        fs::rename(&path, dir.path().join("old.log"))?;
        assert!(log.read(Some(old.offset))?.text.is_empty());
        fs::write(&path, "new game\n")?;
        let new = log.read(Some(old.offset))?;
        assert!(new.reset);
        assert_eq!(new.text, "new game\n");
        fs::write(&path, "rewritten and longer\n")?;
        let rewrite = log.read(Some(new.offset))?;
        assert!(rewrite.reset);
        assert_eq!(rewrite.text, "rewritten and longer\n");
        fs::write(&path, "short\n")?;
        assert_eq!(log.read(Some(rewrite.offset))?.text, "short\n");
        Ok(())
    }

    #[test]
    fn bounds_catch_up_without_returning_a_partial_first_line() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("latest.log");
        let mut log = GameLog::new(path.clone(), Arc::default());
        fs::write(&path, format!("{}\nlast\n", "a".repeat(WINDOW as usize)))?;
        assert_eq!(log.read(None)?.text, "last\n");
        Ok(())
    }
}
