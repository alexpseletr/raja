use serde::Deserialize;
use std::path::PathBuf;
use std::process::Command;

#[derive(Debug, Clone, Deserialize)]
pub struct LsblkDevice {
    #[serde(rename = "NAME")]
    pub name: String,
    #[serde(rename = "PATH")]
    pub path: String,
    #[serde(rename = "TYPE")]
    pub type_: Option<String>,
    #[serde(rename = "FSTYPE")]
    pub fstype: Option<String>,
    #[serde(rename = "SIZE")]
    pub size: Option<String>,
    #[serde(rename = "MOUNTPOINTS")]
    pub mountpoints: Option<Vec<Option<String>>>,
    #[serde(rename = "MODEL")]
    pub model: Option<String>,
    #[serde(rename = "TRAN")]
    pub tran: Option<String>,
    #[serde(rename = "RM")]
    pub rm: Option<bool>,
    #[serde(rename = "RO")]
    pub ro: Option<bool>,
}

#[derive(Debug, Clone)]
pub enum DeviceKind {
    Mounted { path: PathBuf },
    Mountable,
    Encrypted,
    /// Visible but cannot be mounted directly (no filesystem, swap, whole disk, etc.)
    Unmounted,
}

#[derive(Debug, Clone)]
pub struct Device {
    pub name: String,
    pub block_path: String,
    pub size: String,
    pub kind: DeviceKind,
    pub encrypted: bool,
}

fn is_removable(d: &LsblkDevice) -> bool {
    d.rm == Some(true) || d.tran.as_deref() == Some("usb")
}

fn mountpoints(d: &LsblkDevice) -> Vec<PathBuf> {
    d.mountpoints
        .as_ref()
        .map(|v| {
            v.iter()
                .filter_map(|m| m.as_ref().map(PathBuf::from))
                .collect()
        })
        .unwrap_or_default()
}

fn lsblk_devices() -> Vec<LsblkDevice> {
    let output = Command::new("lsblk")
        .args([
            "-J",
            "-b",
            "-o",
            "NAME,PATH,TYPE,FSTYPE,SIZE,MOUNTPOINTS,MODEL,TRAN,RM,RO",
        ])
        .output();

    let Ok(output) = output else { return Vec::new() };
    let Ok(json) = serde_json::from_slice::<serde_json::Value>(&output.stdout) else {
        return Vec::new();
    };

    fn walk(node: &serde_json::Value, out: &mut Vec<LsblkDevice>) {
        if let Some(arr) = node.as_array() {
            for item in arr {
                walk(item, out);
            }
            return;
        }
        let Some(obj) = node.as_object() else { return };
        if let Ok(d) = serde_json::from_value::<LsblkDevice>(serde_json::Value::Object(obj.clone())) {
            out.push(d);
        }
        if let Some(children) = obj.get("children") {
            walk(children, out);
        }
    }

    let mut flat = Vec::new();
    if let Some(blockdevices) = json.get("blockdevices") {
        walk(blockdevices, &mut flat);
    }
    flat
}

fn classify(d: &LsblkDevice) -> Option<DeviceKind> {
    let mps = mountpoints(d);
    if let Some(mp) = mps.first() {
        return Some(DeviceKind::Mounted { path: mp.clone() });
    }
    let fstype = d.fstype.as_deref().unwrap_or("");
    if d.type_.as_deref() == Some("crypt") || fstype == "crypto_LUKS" {
        return Some(DeviceKind::Encrypted);
    }
    if matches!(d.type_.as_deref(), Some("part") | Some("disk"))
        && !fstype.is_empty()
        && fstype != "swap"
        && fstype != "LVM2_member"
        && fstype != "linux_raid_member"
        && !fstype.contains("BitLocker")
    {
        return Some(DeviceKind::Mountable);
    }
    if matches!(d.type_.as_deref(), Some("disk") | Some("part") | Some("crypt")) {
        return Some(DeviceKind::Unmounted);
    }
    None
}

fn to_device(d: &LsblkDevice, kind: DeviceKind) -> Device {
    let encrypted = matches!(kind, DeviceKind::Encrypted);
    Device {
        name: d.model.clone().unwrap_or_else(|| d.name.clone()),
        block_path: d.path.clone(),
        size: human_size(d.size.as_deref().unwrap_or("0").parse().unwrap_or(0)),
        kind,
        encrypted,
    }
}

/// All block devices (mounted and unmounted), excluding virtual devices.
pub fn list_all_devices() -> Vec<Device> {
    let mut devices = Vec::new();

    for d in lsblk_devices() {
        // skip virtual devices
        if d.name.starts_with("loop") || d.name.starts_with("ram") || d.name.starts_with("zram") {
            continue;
        }
        let Some(kind) = classify(&d) else { continue };
        devices.push(to_device(&d, kind));
    }

    devices.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    devices
}

/// List interesting devices: mounted volumes and removable unmounted partitions.
pub fn list_devices() -> Vec<Device> {
    let mut devices = Vec::new();
    let mut seen_mounts = std::collections::HashSet::new();

    let flat = lsblk_devices();

    for d in &flat {
        let mps = mountpoints(d);
        if let Some(mp) = mps.first() {
            let interesting = mp.starts_with("/run/media")
                || mp.starts_with("/media")
                || mp.starts_with("/mnt")
                || is_removable(d);
            if interesting {
                seen_mounts.insert(mp.clone());
                devices.push(Device {
                    name: display_name(d, mp),
                    block_path: d.path.clone(),
                    size: human_size(d.size.as_deref().unwrap_or("0").parse().unwrap_or(0)),
                    kind: DeviceKind::Mounted { path: mp.clone() },
                    encrypted: false,
                });
            }
            continue;
        }
        let fstype = d.fstype.as_deref().unwrap_or("");
        let is_crypt = d.type_.as_deref() == Some("crypt") || fstype == "crypto_LUKS";
        if is_crypt {
            devices.push(Device {
                name: d.model.clone().unwrap_or_else(|| d.name.clone()),
                block_path: d.path.clone(),
                size: human_size(d.size.as_deref().unwrap_or("0").parse().unwrap_or(0)),
                kind: DeviceKind::Encrypted,
                encrypted: true,
            });
        } else if matches!(d.type_.as_deref(), Some("part") | Some("disk"))
            && !fstype.is_empty()
            && fstype != "swap"
            && fstype != "LVM2_member"
            && fstype != "linux_raid_member"
            && !fstype.contains("BitLocker")
        {
            devices.push(Device {
                name: d.model.clone().unwrap_or_else(|| d.name.clone()),
                block_path: d.path.clone(),
                size: human_size(d.size.as_deref().unwrap_or("0").parse().unwrap_or(0)),
                kind: DeviceKind::Mountable,
                encrypted: false,
            });
        }
    }

    // Also pick up mounts under /run/media not reported with mountpoints
    if let Ok(user) = std::env::var("USER") {
        let media_dir = PathBuf::from(format!("/run/media/{user}"));
        if let Ok(rd) = std::fs::read_dir(&media_dir) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() && !seen_mounts.contains(&p) {
                    let label = e.file_name().to_string_lossy().to_string();
                    devices.push(Device {
                        name: label.clone(),
                        block_path: String::new(),
                        size: String::new(),
                        kind: DeviceKind::Mounted { path: p },
                        encrypted: false,
                    });
                }
            }
        }
    }

    devices
}

fn display_name(d: &LsblkDevice, mp: &PathBuf) -> String {
    if let Some(m) = &d.model {
        if !m.trim().is_empty() {
            return format!("{} ({})", m.trim(), mp.display());
        }
    }
    mp.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| d.name.clone())
}

fn human_size(bytes: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut val = bytes as f64;
    let mut i = 0;
    while val >= 1024.0 && i < units.len() - 1 {
        val /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{} B", bytes)
    } else if val >= 100.0 {
        format!("{:.0} {}", val, units[i])
    } else {
        format!("{:.1} {}", val, units[i])
    }
}

/// Mount a block device via udisksctl. Returns the mount point if successful.
pub fn mount_device(block: &str) -> Result<PathBuf, String> {
    let out = Command::new("udisksctl")
        .args(["mount", "-b", block])
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).to_string());
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    // Output like: "Mounted /dev/sdb1 at /run/media/user/LABEL"
    for line in stdout.lines() {
        if let Some(pos) = line.rfind(" at ") {
            let p = line[pos + 4..].trim();
            if p.starts_with('/') {
                return Ok(PathBuf::from(p));
            }
        }
    }
    // Fallback: search /run/media
    if let Ok(user) = std::env::var("USER") {
        let dir = PathBuf::from(format!("/run/media/{user}"));
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                if e.path().is_dir() {
                    return Ok(e.path());
                }
            }
        }
    }
    Err("mounted but mountpoint unknown".into())
}

/// Unmount a mounted path via gio (works with mountpoints) or udisksctl.
pub fn unmount_path(path: &PathBuf) -> Result<(), String> {
    let uri = format!("file://{}", path.display());
    let out = Command::new("gio")
        .args(["mount", "-u", &uri])
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(());
    }
    // Fallback: udisksctl unmount -b <block device path>
    let out2 = Command::new("udisksctl")
        .args(["unmount", "-b", &path.to_string_lossy()])
        .output()
        .map_err(|e| e.to_string())?;
    if out2.status.success() {
        return Ok(());
    }
    Err(String::from_utf8_lossy(&out2.stderr).to_string())
}

/// Unlock an encrypted device. `passphrase` is written to a temp keyfile for udisksctl.
/// Returns the cleartext device path (e.g. /dev/mapper/luks-xxx) if reported.
pub fn unlock_device(block: &str, passphrase: &str) -> Result<String, String> {
    let keyfile = std::env::temp_dir().join(format!("raja-key-{}", std::process::id()));
    std::fs::write(&keyfile, passphrase).map_err(|e| e.to_string())?;
    let out = Command::new("udisksctl")
        .args([
            "unlock",
            "-b",
            block,
            "--key-file",
            keyfile.to_str().unwrap_or(""),
        ])
        .output()
        .map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&keyfile);
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).to_string());
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    // "unlocked /dev/mapper/xxx" or "Unlocked device /dev/mapper/xxx"
    for token in stdout.split_whitespace() {
        if token.starts_with("/dev/") {
            return Ok(token.to_string());
        }
    }
    Ok(String::new())
}

/// Eject/power off a removable drive (best-effort by block device).
pub fn eject_device(block: &str) -> Result<(), String> {
    let out = Command::new("udisksctl")
        .args(["power-off", "-b", block])
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).to_string())
    }
}

fn disk_base(block: &str) -> &str {
    block.trim_end_matches(|c: char| c.is_ascii_digit())
}

/// True when the given block device (or its parent disk) is removable.
pub fn is_removable_block(block: &str) -> bool {
    if block.is_empty() {
        return false;
    }
    let base = disk_base(block);
    lsblk_devices()
        .iter()
        .any(|d| (d.path == block || d.path == base) && is_removable(d))
}

/// Safely remove a device: unmount every mounted filesystem belonging to it
/// (including partitions) and then power it off with udisksctl.
pub fn safely_remove(block: &str) -> Result<(), String> {
    if block.is_empty() {
        return Err("No block device associated with this item".into());
    }
    let base = disk_base(block);
    let mut errors = Vec::new();

    for dev in lsblk_devices() {
        let belongs = dev.path == block || dev.path == base || dev.path.starts_with(base);
        if !belongs {
            continue;
        }
        for mp in mountpoints(&dev) {
            if let Err(e) = unmount_path(&mp) {
                errors.push(e);
            }
        }
    }

    // Power off only makes sense for removable drives; for fixed disks
    // (e.g. SSDs) "safely remove" just unmounts everything.
    if is_removable_block(block) {
        let target = disk_base(block);
        if let Err(e) = eject_device(target) {
            errors.push(e);
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(
        name: &str,
        path: &str,
        type_: Option<&str>,
        fstype: Option<&str>,
        mountpoints: Option<Vec<Option<String>>>,
        tran: Option<&str>,
        rm: Option<bool>,
    ) -> LsblkDevice {
        LsblkDevice {
            name: name.into(),
            path: path.into(),
            type_: type_.map(Into::into),
            fstype: fstype.map(Into::into),
            size: Some("1024".into()),
            mountpoints,
            model: Some("TestDisk".into()),
            tran: tran.map(Into::into),
            rm,
            ro: Some(false),
        }
    }

    #[test]
    fn classify_mounted_wins_first() {
        let d = dev(
            "sda1",
            "/dev/sda1",
            Some("part"),
            Some("ext4"),
            Some(vec![Some("/".into()), None]),
            None,
            None,
        );
        match classify(&d) {
            Some(DeviceKind::Mounted { path }) => assert_eq!(path, PathBuf::from("/")),
            other => panic!("expected Mounted, got {:?}", other.map(|k| std::mem::discriminant(&k))),
        }
    }

    #[test]
    fn classify_encrypted() {
        let crypt = dev("sdb1", "/dev/sdb1", Some("crypt"), None, None, Some("usb"), Some(true));
        assert!(matches!(classify(&crypt), Some(DeviceKind::Encrypted)));
        let luks = dev("sdc1", "/dev/sdc1", Some("part"), Some("crypto_LUKS"), None, None, None);
        assert!(matches!(classify(&luks), Some(DeviceKind::Encrypted)));
    }

    #[test]
    fn classify_mountable_and_unmounted() {
        let part = dev("sda2", "/dev/sda2", Some("part"), Some("ntfs"), None, None, None);
        assert!(matches!(classify(&part), Some(DeviceKind::Mountable)));
        let disk = dev("sda", "/dev/sda", Some("disk"), None, None, None, None);
        assert!(matches!(classify(&disk), Some(DeviceKind::Unmounted)));
        let swap = dev("sda3", "/dev/sda3", Some("part"), Some("swap"), None, None, None);
        assert!(matches!(classify(&swap), Some(DeviceKind::Unmounted)));
        let loopdev = dev("loop0", "/dev/loop0", Some("loop"), Some("squashfs"), None, None, None);
        assert!(classify(&loopdev).is_none());
    }

    #[test]
    fn mountpoints_filters_empty() {
        let d = dev(
            "x",
            "/dev/x",
            None,
            None,
            Some(vec![None, Some("/a".into()), None, Some("/b".into())]),
            None,
            None,
        );
        let mps = mountpoints(&d);
        assert_eq!(mps, vec![PathBuf::from("/a"), PathBuf::from("/b")]);
    }

    #[test]
    fn is_removable_detection() {
        assert!(is_removable(&dev("a", "/dev/a", None, None, None, Some("usb"), None)));
        assert!(is_removable(&dev("b", "/dev/b", None, None, None, None, Some(true))));
        assert!(!is_removable(&dev("c", "/dev/c", None, None, None, Some("sata"), Some(false))));
    }

    #[test]
    fn human_size_formats() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(human_size(5 * 1024 * 1024 * 1024), "5.0 GB");
    }

    #[test]
    fn disk_base_strips_partition_suffix() {
        assert_eq!(disk_base("/dev/sdb1"), "/dev/sdb");
        assert_eq!(disk_base("/dev/sda"), "/dev/sda");
        assert_eq!(disk_base("/dev/nvme0n1p3"), "/dev/nvme0n1p");
    }

    #[test]
    fn lsblk_device_deserializes() {
        let json = serde_json::json!({
            "NAME": "sda1", "PATH": "/dev/sda1", "TYPE": "part",
            "FSTYPE": "ext4", "SIZE": "2048", "MOUNTPOINTS": ["/boot", null],
            "MODEL": "SSD", "TRAN": "sata", "RM": false, "RO": false
        });
        let d: LsblkDevice = serde_json::from_value(json).unwrap();
        assert_eq!(d.name, "sda1");
        assert_eq!(d.path, "/dev/sda1");
        assert_eq!(d.type_.as_deref(), Some("part"));
        assert_eq!(d.mountpoints.as_ref().unwrap().len(), 2);
        assert_eq!(d.rm, Some(false));
    }

    #[test]
    fn to_device_uses_model_and_human_size() {
        let d = dev("sda1", "/dev/sda1", Some("part"), Some("ext4"), None, None, None);
        let dev = to_device(&d, DeviceKind::Mountable);
        assert_eq!(dev.name, "TestDisk");
        assert_eq!(dev.block_path, "/dev/sda1");
        assert!(!dev.encrypted);
        let enc = to_device(&d, DeviceKind::Encrypted);
        assert!(enc.encrypted);
    }
}
