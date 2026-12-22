use anyhow::Result;
use gio::prelude::*;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct FileEntry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub size: u64,
    pub modified: Option<std::time::SystemTime>,
    pub file_type: String,
    pub icon: Option<gio::Icon>,
    pub hidden: bool,
}

const QUERY: &str = "standard::name,standard::display-name,standard::type,standard::size,standard::modified-time,standard::icon,standard::is-hidden,standard::symlink-target,standard::content-type";

pub fn entry_from_file(file: &gio::File, show_hidden: bool) -> Option<FileEntry> {
    let info = file
        .query_info(QUERY, gio::FileQueryInfoFlags::empty(), None::<&gio::Cancellable>)
        .ok()?;

    let name = info
        .attribute_as_string("standard::display-name")
        .map(|s| s.to_string())
        .unwrap_or_else(|| {
            file.path()
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
                .unwrap_or_default()
        });

    let hidden = info.boolean("standard::is-hidden") || name.starts_with('.');
    if hidden && !show_hidden {
        return None;
    }

    let ftype = info.file_type();
    let is_dir = ftype == gio::FileType::Directory;
    let is_symlink = info
        .attribute_as_string("standard::symlink-target")
        .map(|s| !s.is_empty())
        .unwrap_or(false);

    let icon = info.icon();
    let size = info.size() as u64;
    let modified = info
        .modification_date_time()
        .map(|dt| std::time::UNIX_EPOCH + std::time::Duration::from_secs(dt.to_unix().max(0) as u64));
    let file_type = info
        .attribute_as_string("standard::content-type")
        .map(|s| s.to_string())
        .unwrap_or_default();

    Some(FileEntry {
        path: file.path()?,
        name,
        is_dir,
        is_symlink,
        size,
        modified,
        file_type,
        icon,
        hidden,
    })
}

/// List the immediate children of a directory.
pub fn list_dir(path: &Path, show_hidden: bool) -> Result<Vec<FileEntry>> {
    let dir = gio::File::for_path(path);
    let enumerator = dir.enumerate_children(
        QUERY,
        gio::FileQueryInfoFlags::empty(),
        None::<&gio::Cancellable>,
    )?;

    let mut entries = Vec::new();
    for info in enumerator {
        let info = info?;
        let child = dir.child(&info.name());
        if let Some(e) = entry_from_file(&child, show_hidden) {
            entries.push(e);
        }
    }
    Ok(entries)
}

/// Recursive search for files whose name contains `query` under `root`.
pub fn search_dir(
    root: &Path,
    query: &str,
    show_hidden: bool,
    max_results: usize,
) -> Vec<FileEntry> {
    let mut results = Vec::new();
    let q = query.to_lowercase();
    for entry in walkdir::WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| {
            if !show_hidden {
                let name = e.file_name().to_string_lossy();
                if name.starts_with('.') && e.depth() > 0 {
                    return false;
                }
            }
            true
        })
        .filter_map(|e| e.ok())
    {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.to_lowercase().contains(&q) {
            let path = entry.path().to_path_buf();
            if let Some(e) = entry_from_file(&gio::File::for_path(&path), true) {
                if show_hidden || !e.hidden {
                    results.push(e);
                }
            }
            if results.len() >= max_results {
                break;
            }
        }
    }
    results
}

/// Human-readable size string using i18n units.
pub fn format_size(size: u64) -> String {
    if size < 1024 {
        return crate::i18n::tf("file.size.b", &[&size.to_string()]);
    }
    let mut val = size as f64;
    let mut unit = 0;
    while val >= 1024.0 && unit < 4 {
        val /= 1024.0;
        unit += 1;
    }
    let key = match unit {
        1 => "file.size.kb",
        2 => "file.size.mb",
        3 => "file.size.gb",
        4 => "file.size.tb",
        _ => "file.size.b",
    };
    let num = if val >= 100.0 {
        format!("{:.0}", val)
    } else {
        format!("{:.1}", val)
    };
    crate::i18n::tf(key, &[&num])
}

/// Minimal date formatting without chrono dependency.
mod civil {
    use std::time::SystemTime;

    pub struct DateTime {
        pub y: i64,
        pub m: u32,
        pub d: u32,
        pub hh: u32,
        pub mm: u32,
    }
    impl std::fmt::Display for DateTime {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(
                f,
                "{:04}-{:02}-{:02} {:02}:{:02}",
                self.y, self.m, self.d, self.hh, self.mm
            )
        }
    }

    pub fn from_system(t: SystemTime) -> DateTime {
        let secs = t
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let days = secs.div_euclid(86400);
        let rem = secs.rem_euclid(86400);
        let z = days + 719468;
        let era = z.div_euclid(146097);
        let doe = z.rem_euclid(146097);
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let y = if m <= 2 { y + 1 } else { y };
        DateTime {
            y,
            m: m as u32,
            d: d as u32,
            hh: (rem / 3600) as u32,
            mm: ((rem % 3600) / 60) as u32,
        }
    }
}

pub fn format_date(t: Option<std::time::SystemTime>) -> String {
    match t {
        Some(time) => civil::from_system(time).to_string(),
        None => String::new(),
    }
}

/// Open a file or directory with the default application.
pub fn open_path(path: &Path) -> Result<()> {
    let uri = format!("file://{}", path.display());
    gio::AppInfo::launch_default_for_uri(&uri, None::<&gio::AppLaunchContext>)?;
    Ok(())
}

pub fn trash_path(path: &Path) -> Result<()> {
    let file = gio::File::for_path(path);
    file.trash(None::<&gio::Cancellable>)?;
    Ok(())
}

/// Copy a file or directory recursively into `dst_dir`.
pub fn copy_recursive(src: &Path, dst_dir: &Path) -> Result<()> {
    let name = src
        .file_name()
        .ok_or_else(|| anyhow::anyhow!("invalid source"))?
        .to_string_lossy()
        .to_string();
    copy_one(src, &dst_dir.join(&name))
}

fn copy_one(src: &Path, dst: &Path) -> Result<()> {
    let meta = std::fs::metadata(src)?;
    if meta.is_dir() {
        std::fs::create_dir_all(dst)?;
        for entry in std::fs::read_dir(src)? {
            let entry = entry?;
            copy_one(&entry.path(), &dst.join(entry.file_name()))?;
        }
    } else {
        std::fs::copy(src, dst)?;
        // preserve permissions best-effort
        if let Ok(meta) = std::fs::metadata(src) {
            let _ = std::fs::set_permissions(dst, meta.permissions());
        }
    }
    Ok(())
}

pub fn rename_path(src: &Path, new_name: &str) -> Result<PathBuf> {
    let dst = src.with_file_name(new_name);
    std::fs::rename(src, &dst)?;
    Ok(dst)
}



#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("raja-test-{}-{}", tag, std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn format_date_known_values() {
        assert_eq!(
            format_date(Some(std::time::UNIX_EPOCH)),
            "1970-01-01 00:00"
        );
        // 2024-02-29 12:34 UTC (leap day)
        let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1709210040);
        assert_eq!(civil::from_system(t).to_string(), "2024-02-29 12:34");
        assert_eq!(format_date(None), "");
    }

    #[test]
    fn format_size_contains_value() {
        assert!(format_size(0).contains('0'));
        assert!(format_size(500).contains("500"));
        assert!(format_size(5 * 1024).contains('5'));
        assert!(format_size(5 * 1024 * 1024).contains('5'));
    }

    #[test]
    fn list_dir_filters_hidden() {
        let dir = tmpdir("list");
        fs::write(dir.join("visible.txt"), b"x").unwrap();
        fs::create_dir(dir.join("visible_dir")).unwrap();
        fs::write(dir.join(".hidden"), b"x").unwrap();

        let entries = list_dir(&dir, false).unwrap();
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().all(|e| !e.hidden));
        assert!(entries.iter().any(|e| e.is_dir));

        let all = list_dir(&dir, true).unwrap();
        assert_eq!(all.len(), 3);
        assert!(all.iter().any(|e| e.hidden));
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn search_dir_finds_and_hides() {
        let dir = tmpdir("search");
        fs::create_dir_all(dir.join("sub/deep")).unwrap();
        fs::write(dir.join("sub/deep/report_final.txt"), b"x").unwrap();
        fs::write(dir.join("sub/other.txt"), b"x").unwrap();
        fs::write(dir.join(".hidden_report.txt"), b"x").unwrap();

        let hits = search_dir(&dir, "report", false, 100);
        assert_eq!(hits.len(), 1);
        assert!(hits[0].name.contains("report_final"));

        let all = search_dir(&dir, "report", true, 100);
        assert_eq!(all.len(), 2);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn rename_and_copy_roundtrip() {
        let dir = tmpdir("ops");
        let src = dir.join("old name.txt");
        fs::write(&src, b"data").unwrap();

        let dst = rename_path(&src, "new name.txt").unwrap();
        assert!(dst.exists());
        assert!(!src.exists());

        let dest_dir = dir.join("dest");
        fs::create_dir_all(&dest_dir).unwrap();
        copy_recursive(&dst, &dest_dir).unwrap();
        assert!(dest_dir.join("new name.txt").exists());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn copy_recursive_nested_dirs() {
        let dir = tmpdir("copy-nested");
        let src = dir.join("tree");
        fs::create_dir_all(src.join("a/b/c")).unwrap();
        fs::write(src.join("top.txt"), b"top").unwrap();
        fs::write(src.join("a/b/c/deep.txt"), b"deep").unwrap();

        let dest = dir.join("dest");
        fs::create_dir_all(&dest).unwrap();
        copy_recursive(&src, &dest).unwrap();

        assert_eq!(fs::read(dest.join("tree/top.txt")).unwrap(), b"top");
        assert_eq!(
            fs::read(dest.join("tree/a/b/c/deep.txt")).unwrap(),
            b"deep"
        );
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn copy_recursive_missing_source_fails() {
        let dir = tmpdir("copy-missing");
        assert!(copy_recursive(&dir.join("nope"), &dir).is_err());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn list_dir_missing_path_errors() {
        assert!(list_dir(&PathBuf::from("/definitely/not/a/dir-xyz"), false).is_err());
    }

    #[test]
    fn search_dir_respects_max_results() {
        let dir = tmpdir("search-max");
        for i in 0..10 {
            fs::write(dir.join(format!("match_{i}.txt")), b"x").unwrap();
        }
        let hits = search_dir(&dir, "match", false, 3);
        assert_eq!(hits.len(), 3);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn search_dir_prunes_hidden_dirs() {
        let dir = tmpdir("search-hidden-dir");
        fs::create_dir_all(dir.join(".git/objects")).unwrap();
        fs::write(dir.join(".git/objects/pack_file"), b"x").unwrap();
        fs::write(dir.join("visible_file"), b"x").unwrap();

        // Without hidden files the .git subtree is never descended into.
        let hits = search_dir(&dir, "file", false, 100);
        assert!(hits.iter().all(|e| !e.path.to_string_lossy().contains(".git")));
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn format_size_unit_boundaries() {
        // Just below each boundary stays in the smaller unit.
        assert!(format_size(1023).contains("1023"));
        let kb = format_size(1024);
        assert!(kb.contains('K') || kb.contains('k'));
        assert!(format_size(1024 * 1024).contains('M') || format_size(1024 * 1024).contains('m'));
        assert!(format_size(1024u64.pow(3)).contains('G') || format_size(1024u64.pow(3)).contains('g'));
        assert!(format_size(1024u64.pow(4)).contains('T') || format_size(1024u64.pow(4)).contains('t'));
        // Very large values clamp at TB.
        assert!(format_size(u64::MAX).contains('T') || format_size(u64::MAX).contains('t'));
    }

    #[test]
    fn format_date_more_epochs() {
        // 2000-01-01 00:00:00 UTC
        let y2k = std::time::UNIX_EPOCH + std::time::Duration::from_secs(946684800);
        assert_eq!(format_date(Some(y2k)), "2000-01-01 00:00");
        // Pre-epoch timestamps clamp to 0 seconds -> 1970.
        let before = std::time::UNIX_EPOCH - std::time::Duration::from_secs(10);
        assert_eq!(format_date(Some(before)), "1970-01-01 00:00");
    }
}
