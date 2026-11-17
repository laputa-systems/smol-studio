use super::*;
use std::time::SystemTime;

const PAGE_SIZE: usize = 25;

#[derive(Clone, Debug)]
pub enum TransferRecord {
    ToCloud(Box<Record>),
    ToLocal(Box<crate::machine_return::Record>),
}
#[derive(Clone, Debug)]
pub struct HistoryEntry {
    pub id: String,
    pub record: Result<TransferRecord>,
}

#[derive(Clone, Debug, Default)]
pub struct History {
    pub entries: Vec<HistoryEntry>,
    pub offset: usize,
    pub total: usize,
}
impl History {
    pub fn previous(&self) -> Option<usize> {
        (self.offset > 0).then(|| self.offset.saturating_sub(PAGE_SIZE))
    }
    pub fn next(&self) -> Option<usize> {
        let next = self.offset + self.entries.len();
        (next < self.total).then_some(next)
    }
}

/// Read history on the existing worker, without credentials or cloud requests.
/// Load only one page of bounded records; a damaged record stays visible.
pub(crate) fn history_in(root: &Path, offset: usize) -> Result<History> {
    let directories = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(History::default()),
        Err(e) => return Err(format!("Cannot read transfer history: {e}")),
    };
    let mut locations = Vec::new();
    for entry in directories {
        let entry = entry.map_err(|e| format!("Cannot read transfer history: {e}"))?;
        let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !id.starts_with("move-") && !id.starts_with("return-") {
            continue;
        }
        let is_directory = entry.file_type().map_err(|e| e.to_string())?.is_dir();
        let modified = if is_directory {
            fs::symlink_metadata(entry.path().join("record.json"))
                .and_then(|m| m.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH)
        } else {
            SystemTime::UNIX_EPOCH
        };
        locations.push((modified, id, is_directory));
    }
    locations.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let total = locations.len();
    let offset = (offset.min(total.saturating_sub(1)) / PAGE_SIZE) * PAGE_SIZE;
    let entries = locations
        .into_iter()
        .skip(offset)
        .take(PAGE_SIZE)
        .map(|(_, id, is_directory)| {
            let record = if is_directory {
                if id.starts_with("return-") {
                    crate::machine_return::Journal::load(root, &id)
                        .map(|(_, r)| TransferRecord::ToLocal(Box::new(r)))
                } else {
                    Journal::load(root.to_owned(), &id)
                        .map(|(_, r)| TransferRecord::ToCloud(Box::new(r)))
                }
            } else {
                Err("The saved transfer location is not a regular folder.".into())
            };
            HistoryEntry { id, record }
        })
        .collect();
    Ok(History {
        entries,
        offset,
        total,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_record(root: &Path, id: &str, account: &str, complete: bool) {
        let dir = root.join(id);
        fs::create_dir_all(&dir).unwrap();
        let value = serde_json::json!({
            "plan": {
                "runtime": {"executable":"unused-cli", "state_dir":null},
                "source": {"name":"dev", "created_at":1, "pid":2, "state":"running", "cpus":1,"memory_mib":512,"branchable":true,"mounts":0,"image":null},
                "account":account,"account_label":"Team","endpoint":"https://example.invalid",
                "cloud_name":"dev","outbound":false
            },
            "stage":"Starting cloud machine", "checkpoint_file":null,"checkpoint_id":"ckpt-owned",
            "machine_id":"mach-owned", "complete":complete, "error":null
        });
        fs::write(dir.join("record.json"), value.to_string()).unwrap();
    }

    #[test]
    fn history_keeps_older_interrupted_moves_and_corruption_visible_without_latest_pointer() {
        let root = tempfile::tempdir().unwrap();
        write_record(root.path(), "move-old", "original-account", false);
        write_record(root.path(), "move-new", "other-account", true);
        fs::create_dir(root.path().join("move-broken")).unwrap();
        fs::write(root.path().join("latest.json"), b"invalid JSON").unwrap();
        let history = history_in(root.path(), 0).unwrap();
        assert_eq!(history.total, 3);
        let old = history
            .entries
            .iter()
            .find(|e| e.id == "move-old")
            .unwrap()
            .record
            .as_ref()
            .unwrap();
        let TransferRecord::ToCloud(old) = old else {
            panic!("wrong direction")
        };
        assert_eq!(old.id, "move-old"); // Legacy records receive their directory identity.
        assert_eq!(old.plan.account, "original-account");
        assert!(!old.complete);
        assert!(
            history
                .entries
                .iter()
                .find(|e| e.id == "move-broken")
                .unwrap()
                .record
                .is_err()
        );
        assert_eq!(
            fs::read(root.path().join("latest.json")).unwrap(),
            b"invalid JSON"
        );
    }

    #[test]
    fn history_pages_reach_every_record_and_clamp_a_removed_last_page() {
        let root = tempfile::tempdir().unwrap();
        for i in 0..57 {
            write_record(root.path(), &format!("move-{i:03}"), "team", false);
        }
        let first = history_in(root.path(), 0).unwrap();
        assert_eq!(first.entries.len(), 25);
        assert_eq!(first.previous(), None);
        let second = history_in(root.path(), first.next().unwrap()).unwrap();
        let last = history_in(root.path(), second.next().unwrap()).unwrap();
        assert_eq!(last.entries.len(), 7);
        assert_eq!(last.next(), None);
        assert_eq!(last.previous(), Some(25));
        let ids: std::collections::HashSet<_> = first
            .entries
            .iter()
            .chain(&second.entries)
            .chain(&last.entries)
            .map(|e| &e.id)
            .collect();
        assert_eq!(ids.len(), 57);
        for row in last.entries {
            fs::remove_dir_all(root.path().join(row.id)).unwrap();
        }
        assert_eq!(history_in(root.path(), 50).unwrap().offset, 25);
        assert_eq!(history_in(root.path(), usize::MAX).unwrap().offset, 25);
    }

    #[test]
    fn history_bounds_records_and_reports_missing_history_as_empty() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(history_in(&root.path().join("absent"), 0).unwrap().total, 0);
        let oversized = root.path().join("move-large");
        fs::create_dir(&oversized).unwrap();
        fs::write(oversized.join("record.json"), vec![b' '; 65 * 1024]).unwrap();
        let history = history_in(root.path(), 0).unwrap();
        assert!(
            history.entries[0]
                .record
                .as_ref()
                .unwrap_err()
                .contains("size limit")
        );
    }
}
