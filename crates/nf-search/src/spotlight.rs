//! Spotlight through `mdfind` (spec 30 §8, spec 31 §3 `content:`).
//!
//! Every function blocks while `mdfind` runs: call them on a background
//! thread. At most `max` result lines are read; the child process is
//! killed afterwards so a huge result set never keeps running.

use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::fold::fold;
use crate::text_score::spotlight_score;

/// Result lines read from one `mdfind` run (spec 30 §4.5, §8).
pub const MAX_LINES: usize = 4_000;

/// Run `mdfind` and read at most `max` records ending in `separator`
/// (`\n`, or `\0` with `-0`). Empty records are skipped.
pub(crate) fn run_mdfind_records(
    args: &[&std::ffi::OsStr],
    max: usize,
    separator: u8,
) -> io::Result<Vec<Vec<u8>>> {
    let mut child = Command::new("/usr/bin/mdfind")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut records = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        for record in BufReader::new(stdout).split(separator) {
            let Ok(record) = record else { break };
            if !record.is_empty() {
                records.push(record);
            }
            if records.len() >= max {
                break;
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    Ok(records)
}

fn run_mdfind(args: &[&std::ffi::OsStr], max: usize) -> io::Result<Vec<PathBuf>> {
    Ok(run_mdfind_records(args, max, b'\n')?
        .into_iter()
        .map(path_from_bytes)
        .collect())
}

/// A path from `mdfind`'s raw output bytes.
pub(crate) fn path_from_bytes(bytes: Vec<u8>) -> PathBuf {
    nf_core::sys::path_from_bytes(bytes)
}

/// `mdfind -name <query>` across all indexed volumes.
pub fn name_search(query: &str, max: usize) -> io::Result<Vec<PathBuf>> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    run_mdfind(&["-name".as_ref(), query.as_ref()], max)
}

/// The Spotlight query for a `content:` term: case- and diacritic-
/// insensitive substring match on the text content. Quotes and
/// backslashes are removed.
pub fn content_query(term: &str) -> String {
    let clean: String = term.chars().filter(|c| !matches!(c, '"' | '\\')).collect();
    format!("kMDItemTextContent == \"*{clean}*\"cd")
}

/// Items under `folder` whose text content contains `term`.
pub fn content_search(folder: &Path, term: &str, max: usize) -> io::Result<Vec<PathBuf>> {
    let term = term.trim();
    if term.is_empty() {
        return Ok(Vec::new());
    }
    let query = content_query(term);
    run_mdfind(
        &["-onlyin".as_ref(), folder.as_os_str(), query.as_ref()],
        max,
    )
}

/// Rank `mdfind -name` hits for `query` (spec 30 §8) and keep the best
/// `limit`. Paths whose name doesn't contain the query as a subsequence
/// are dropped.
pub fn rank_name_hits(paths: Vec<PathBuf>, query: &str, limit: usize) -> Vec<PathBuf> {
    let query = fold(query.trim());
    let mut scored: Vec<(i64, usize, PathBuf)> = paths
        .into_iter()
        .filter_map(|path| {
            let name = fold(&path.file_name()?.to_string_lossy());
            let components = path.components().count().saturating_sub(1);
            let score = spotlight_score(&name, &query, components)?;
            Some((score, name.len(), path))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.truncate(limit);
    scored.into_iter().map(|(_, _, path)| path).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_queries_are_sanitised() {
        assert_eq!(
            content_query("invoice"),
            "kMDItemTextContent == \"*invoice*\"cd"
        );
        assert_eq!(
            content_query("a\"b\\c"),
            "kMDItemTextContent == \"*abc*\"cd"
        );
    }

    #[test]
    fn ranks_exact_names_first() {
        let paths = vec![
            PathBuf::from("/Users/me/plan-final.pdf"),
            PathBuf::from("/Users/me/a/b/plan.pdf"),
            PathBuf::from("/Users/me/unrelated.txt"),
        ];
        let ranked = rank_name_hits(paths, "plan", 40);
        assert_eq!(
            ranked,
            vec![
                PathBuf::from("/Users/me/a/b/plan.pdf"),
                PathBuf::from("/Users/me/plan-final.pdf"),
            ]
        );
    }

    #[test]
    fn empty_queries_run_nothing() {
        assert!(name_search("  ", 10).unwrap().is_empty());
        assert!(content_search(Path::new("/"), " ", 10).unwrap().is_empty());
    }
}
