//! Build the `/work` tar archive uploaded to the container before start.
//!
//! Entries: a leading `work/` directory (0755), one entry per file (0644), and the
//! optional stdin file `work/.runner-stdin` (0644). All owned by uid/gid 10001.

use crate::validate::Job;
use anyhow::Result;
use std::io::Write;

pub const WORK_UID: u64 = 10001;
pub const WORK_GID: u64 = 10001;
pub const STDIN_FILE: &str = ".runner-stdin";

/// Build the tar bytes for a job's files and stdin. Returns `None` when there is
/// nothing to upload (no files and no stdin).
pub fn build_work_tar(job: &Job) -> Result<Option<Vec<u8>>> {
    if job.files.is_empty() && job.stdin.is_none() {
        return Ok(None);
    }
    let mut buf = Vec::new();
    {
        let mut builder = tar::Builder::new(&mut buf);
        builder.mode(tar::HeaderMode::Deterministic);

        // Leading `work/` directory entry.
        let mut dir = tar::Header::new_gnu();
        dir.set_entry_type(tar::EntryType::Directory);
        dir.set_size(0);
        dir.set_mode(0o755);
        dir.set_uid(WORK_UID);
        dir.set_gid(WORK_GID);
        dir.set_mtime(0);
        dir.set_cksum();
        builder.append_data(&mut dir, "work/", std::io::empty())?;

        for (path, content) in &job.files {
            append_file(&mut builder, &format!("work/{path}"), content)?;
        }
        if let Some(stdin) = &job.stdin {
            append_file(
                &mut builder,
                &format!("work/{STDIN_FILE}"),
                stdin.as_bytes(),
            )?;
        }
        builder.finish()?;
    }
    Ok(Some(buf))
}

fn append_file<W: Write>(builder: &mut tar::Builder<W>, name: &str, content: &[u8]) -> Result<()> {
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(tar::EntryType::Regular);
    header.set_size(content.len() as u64);
    header.set_mode(0o644);
    header.set_uid(WORK_UID);
    header.set_gid(WORK_GID);
    header.set_mtime(0);
    header.set_cksum();
    builder.append_data(&mut header, name, content)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::validate::Job;
    use std::collections::BTreeMap;

    fn job_with(files: BTreeMap<String, Vec<u8>>, stdin: Option<&str>) -> Job {
        Job {
            image: "alpine:3.20".into(),
            cmd: vec!["sh".into()],
            env: BTreeMap::new(),
            files,
            stdin: stdin.map(str::to_string),
            timeout_seconds: 60,
            owner: None,
        }
    }

    #[test]
    fn no_files_no_stdin_builds_nothing() {
        let job = job_with(BTreeMap::new(), None);
        assert!(build_work_tar(&job).unwrap().is_none());
    }

    #[test]
    fn tar_round_trips_entries_owners_and_modes() {
        let mut files = BTreeMap::new();
        files.insert("a.txt".to_string(), b"hello".to_vec());
        files.insert("dir/b.txt".to_string(), b"world".to_vec());
        let job = job_with(files, Some("stdin-data"));
        let bytes = build_work_tar(&job).unwrap().unwrap();

        let mut archive = tar::Archive::new(bytes.as_slice());
        let mut seen = Vec::new();
        for entry in archive.entries().unwrap() {
            let entry = entry.unwrap();
            let path = entry.path().unwrap().to_string_lossy().to_string();
            let header = entry.header().clone();
            let mode = header.mode().unwrap();
            let uid = header.uid().unwrap();
            let gid = header.gid().unwrap();
            let mut content = Vec::new();
            let mut e = entry;
            std::io::Read::read_to_end(&mut e, &mut content).unwrap();
            seen.push((path, mode, uid, gid, content));
        }

        assert_eq!(seen.len(), 4);
        assert_eq!(seen[0].0, "work/");
        assert_eq!(seen[0].1, 0o755);
        assert_eq!(seen[0].2, WORK_UID);
        assert_eq!(seen[0].3, WORK_GID);

        let a = seen.iter().find(|e| e.0 == "work/a.txt").unwrap();
        assert_eq!(a.1, 0o644);
        assert_eq!(a.2, WORK_UID);
        assert_eq!(a.3, WORK_GID);
        assert_eq!(a.4, b"hello");

        let b = seen.iter().find(|e| e.0 == "work/dir/b.txt").unwrap();
        assert_eq!(b.4, b"world");

        let stdin = seen.iter().find(|e| e.0 == "work/.runner-stdin").unwrap();
        assert_eq!(stdin.4, b"stdin-data");
        assert_eq!(stdin.1, 0o644);
    }
}
