//! User-editable Custom QEMU/KVM profile (`qemu.json`) schema and validation.
//!
//! Lets power users attach their own UEFI firmware, disks, CPU/machine flags,
//! NICs, and optional guest-agent transport without Sheprd shipping proprietary
//! blobs. Validation blocks QEMU flags that could run arbitrary host commands
//! or hijack Sheprd's QMP/display control sockets.

use crate::{
    Error, Result,
    metadata::{AgentTransport, GuestArch},
    store,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read as _, Write as _},
    path::{Component, Path, PathBuf},
};

/// File inside a Custom VM's folder holding its user-editable QEMU profile.
pub const FILE: &str = "qemu.json";
/// Current schema version of `qemu.json`.
pub const SCHEMA_VERSION: u32 = 1;
/// Upper bound on custom drives and extra arguments.
const MAX_DRIVES: usize = 8;
const MAX_EXTRA_ARGS: usize = 64;

const fn default_version() -> u32 {
    SCHEMA_VERSION
}

fn default_machine() -> String {
    if cfg!(target_arch = "aarch64") {
        "virt".to_owned()
    } else {
        "q35".to_owned()
    }
}

fn default_cpu() -> String {
    "host".to_owned()
}

/// Disk image container format.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiskFormat {
    #[default]
    Raw,
    Qcow2,
}

impl DiskFormat {
    pub fn as_qemu_str(self) -> &'static str {
        match self {
            Self::Raw => "raw",
            Self::Qcow2 => "qcow2",
        }
    }
}

/// Guest storage bus interface.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriveInterface {
    Ide,
    Nvme,
    Sata,
    Usb,
    #[default]
    Virtio,
}

/// Media type for a drive entry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriveMedia {
    Cdrom,
    #[default]
    Disk,
}

/// One storage device declared in `qemu.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomDrive {
    /// Relative path inside the machine folder, or an absolute path for
    /// read-only firmware/ISOs.
    pub file: String,
    #[serde(default)]
    pub format: DiskFormat,
    #[serde(default)]
    pub interface: DriveInterface,
    #[serde(default)]
    pub media: DriveMedia,
    #[serde(default)]
    pub readonly: bool,
}

/// Optional UEFI firmware override in `qemu.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomFirmware {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vars: Option<String>,
}

/// Guest virtual NIC model.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkModel {
    #[serde(rename = "e1000-82545em")]
    E1000_82545em,
    E1000e,
    None,
    #[default]
    Virtio,
    Vmxnet3,
}

impl NetworkModel {
    pub fn qemu_device(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Virtio => Some("virtio-net-pci"),
            Self::Vmxnet3 => Some("vmxnet3"),
            Self::E1000e => Some("e1000e"),
            Self::E1000_82545em => Some("e1000-82545em"),
        }
    }
}

/// Guest display adapter model.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplayDevice {
    Qxl,
    Std,
    #[default]
    VirtioVga,
    VirtioGpu,
    VmwareSvga,
}

impl DisplayDevice {
    pub fn qemu_device(self) -> &'static str {
        match self {
            Self::VirtioVga => "virtio-vga",
            Self::VirtioGpu => "virtio-gpu-pci",
            Self::Qxl => "qxl-vga",
            Self::VmwareSvga => "vmware-svga",
            Self::Std => "VGA",
        }
    }
}

/// Guest pointing device model.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputDevice {
    Ps2,
    #[default]
    UsbTablet,
    VirtioTablet,
}

/// User-editable QEMU/KVM profile stored as `qemu.json` in a Custom VM folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QemuCustomConfig {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default = "GuestArch::host")]
    pub arch: GuestArch,
    #[serde(default = "default_machine")]
    pub machine: String,
    #[serde(default)]
    pub machine_opts: Vec<String>,
    #[serde(default = "default_cpu")]
    pub cpu: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub firmware: Option<CustomFirmware>,
    #[serde(default)]
    pub drives: Vec<CustomDrive>,
    #[serde(default)]
    pub network: NetworkModel,
    #[serde(default)]
    pub display: DisplayDevice,
    #[serde(default)]
    pub input: InputDevice,
    #[serde(default)]
    pub tpm: bool,
    #[serde(default)]
    pub agent: AgentTransport,
    #[serde(default)]
    pub extra_args: Vec<String>,
}

impl Default for QemuCustomConfig {
    fn default() -> Self {
        Self::starter(GuestArch::host(), None)
    }
}

impl QemuCustomConfig {
    /// Generates a clean starter `qemu.json` for a new Custom VM, optionally
    /// attaching a read-only installer ISO.
    pub fn starter(arch: GuestArch, iso: Option<String>) -> Self {
        let mut drives = vec![CustomDrive {
            file: store::DISK.to_owned(),
            format: DiskFormat::Raw,
            interface: DriveInterface::Virtio,
            media: DriveMedia::Disk,
            readonly: false,
        }];
        if let Some(iso) = iso {
            drives.push(CustomDrive {
                file: iso,
                format: DiskFormat::Raw,
                interface: DriveInterface::Sata,
                media: DriveMedia::Cdrom,
                readonly: true,
            });
        }
        let machine = match arch {
            GuestArch::X86_64 => "q35".to_owned(),
            GuestArch::Arm64 => "virt".to_owned(),
        };
        let display = match arch {
            GuestArch::X86_64 => DisplayDevice::VirtioVga,
            GuestArch::Arm64 => DisplayDevice::VirtioGpu,
        };
        Self {
            version: SCHEMA_VERSION,
            arch,
            machine,
            machine_opts: vec!["accel=kvm".to_owned()],
            cpu: "host".to_owned(),
            firmware: Some(CustomFirmware {
                code: None,
                vars: Some(store::EFI_VARS.to_owned()),
            }),
            drives,
            network: NetworkModel::Virtio,
            display,
            input: InputDevice::UsbTablet,
            tpm: false,
            agent: AgentTransport::VirtioSerial,
            extra_args: Vec::new(),
        }
    }

    /// Validates `qemu.json` structure, path boundaries, and blocks unsafe QEMU
    /// flags that could run host commands or hijack Sheprd's sockets.
    pub fn validate(&self, folder: &Path) -> Result<()> {
        let path = folder.join(FILE);
        let invalid = |reason: String| Error::InvalidMetadata {
            path: path.clone(),
            reason,
        };
        if self.version != SCHEMA_VERSION {
            return Err(invalid(format!(
                "unsupported qemu.json version {}",
                self.version
            )));
        }
        if self.machine.trim().is_empty()
            || self.machine.contains(',')
            || self.machine.contains('=')
            || self.machine.contains(' ')
            || self.machine.chars().any(char::is_control)
        {
            return Err(invalid(
                "machine type must be a single QEMU machine name".to_owned(),
            ));
        }
        validate_machine_opts(&self.machine_opts, &path)?;
        if self.cpu.trim().is_empty()
            || self.cpu.contains(' ')
            || self.cpu.chars().any(char::is_control)
        {
            return Err(invalid(
                "cpu must be a single QEMU CPU specification".to_owned(),
            ));
        }
        if self.drives.len() > MAX_DRIVES {
            return Err(invalid(format!("at most {MAX_DRIVES} drives are allowed")));
        }
        for drive in &self.drives {
            resolve_drive_path(folder, drive, &path)?;
        }
        if let Some(fw) = &self.firmware {
            if let Some(vars) = &fw.vars {
                resolve_relative_in_folder(folder, vars, &path)?;
            }
            if let Some(code) = &fw.code {
                resolve_firmware_code_path(folder, code, &path)?;
            }
        }
        if let Err(reason) = self.agent.validate() {
            return Err(invalid(reason.to_owned()));
        }
        if self.extra_args.len() > MAX_EXTRA_ARGS {
            return Err(invalid(format!(
                "at most {MAX_EXTRA_ARGS} extra_args are allowed"
            )));
        }
        validate_extra_args(&self.extra_args, &path)?;
        Ok(())
    }
}

/// Strict allowlist of hardware/acceleration option keys permitted in
/// `machine_opts` (blocking file/backend-loading machine options such as
/// `kernel=`, `initrd=`, `dtb=`, `firmware=`, and `memory-backend=`).
const ALLOWED_MACHINE_OPT_KEYS: &[&str] = &[
    "accel",
    "acpi",
    "gic-version",
    "highmem",
    "hpet",
    "iommu",
    "kernel-irqchip",
    "sata",
    "smm",
    "usb",
    "vmport",
];
const MAX_MACHINE_OPTS: usize = 16;

fn validate_machine_opts(opts: &[String], config_path: &Path) -> Result<()> {
    let invalid = |reason: String| Error::InvalidMetadata {
        path: config_path.to_owned(),
        reason,
    };
    if opts.len() > MAX_MACHINE_OPTS {
        return Err(invalid(format!(
            "at most {MAX_MACHINE_OPTS} machine_opts are allowed"
        )));
    }
    for opt in opts {
        if opt.trim().is_empty()
            || opt.contains(',')
            || opt.contains(' ')
            || opt.contains('/')
            || opt.contains('\\')
            || opt.chars().any(char::is_control)
        {
            return Err(invalid(format!(
                "machine_opts entry `{opt}` contains disallowed characters"
            )));
        }
        let Some((key, val)) = opt.split_once('=') else {
            return Err(invalid(format!(
                "machine_opts entry `{opt}` must be a key=value option"
            )));
        };
        let key_lower = key.to_ascii_lowercase();
        if !ALLOWED_MACHINE_OPT_KEYS.contains(&key_lower.as_str()) {
            return Err(invalid(format!(
                "machine option `{key}` is not allowed in machine_opts"
            )));
        }
        if val.is_empty() {
            return Err(invalid(format!(
                "machine option `{key}` is missing a value"
            )));
        }
    }
    Ok(())
}

/// Allowed extensions for absolute read-only media paths (installer ISOs and
/// disk/firmware images), preventing arbitrary host files (e.g. SSH keys) from
/// being attached to a guest.
const ALLOWED_ABSOLUTE_MEDIA_EXTS: &[&str] = &[
    "iso", "img", "qcow2", "raw", "dmg", "vhd", "vhdx", "vmdk", "fd", "rom", "bin",
];

/// Allowed extensions for absolute read-only UEFI firmware code files.
const ALLOWED_FIRMWARE_EXTS: &[&str] = &["fd", "rom", "bin", "raw"];

fn has_allowed_extension(path: &Path, allowed: &[&str]) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            allowed
                .iter()
                .any(|candidate| ext.eq_ignore_ascii_case(candidate))
        })
}

fn validate_qemu_option_path(raw: &str, config_path: &Path, label: &str) -> Result<()> {
    if raw.contains(',') || raw.contains('=') || raw.chars().any(char::is_control) {
        return Err(Error::InvalidMetadata {
            path: config_path.to_owned(),
            reason: format!("{label} `{raw}` must not contain `,`, `=`, or control characters"),
        });
    }
    Ok(())
}

pub fn resolve_firmware_code_path(
    folder: &Path,
    code: &str,
    config_path: &Path,
) -> Result<PathBuf> {
    if code.trim().is_empty() {
        return Err(Error::InvalidMetadata {
            path: config_path.to_owned(),
            reason: "firmware.code path must not be empty".to_owned(),
        });
    }
    validate_qemu_option_path(code, config_path, "firmware.code")?;
    let raw = Path::new(code);
    validate_no_parent_traversal(raw, config_path)?;
    if !has_allowed_extension(raw, ALLOWED_FIRMWARE_EXTS) {
        return Err(Error::InvalidMetadata {
            path: config_path.to_owned(),
            reason: format!(
                "firmware.code `{code}` must be a firmware image (.fd, .rom, .bin, or .raw)"
            ),
        });
    }
    if raw.is_absolute() {
        validate_canonical_extension(raw, ALLOWED_FIRMWARE_EXTS, config_path, "firmware.code")?;
        Ok(raw.to_path_buf())
    } else {
        resolve_relative_in_folder(folder, code, config_path)
    }
}

fn validate_canonical_extension(
    path: &Path,
    allowed: &[&str],
    config_path: &Path,
    label: &str,
) -> Result<()> {
    if let Ok(resolved) = fs::canonicalize(path) {
        if !has_allowed_extension(&resolved, allowed) {
            return Err(Error::InvalidMetadata {
                path: config_path.to_owned(),
                reason: format!(
                    "{label} `{}` resolves to `{}` without an allowed image extension",
                    path.display(),
                    resolved.display()
                ),
            });
        }
        validate_qemu_option_path(&resolved.to_string_lossy(), config_path, label)?;
    }
    Ok(())
}

/// Resolves a drive path from `qemu.json`. Writable drives must stay inside
/// `folder`; read-only CD-ROM/media drives may point to an absolute image path
/// with an explicit disk/ISO extension and no `..` traversal components.
pub fn resolve_drive_path(
    folder: &Path,
    drive: &CustomDrive,
    config_path: &Path,
) -> Result<PathBuf> {
    if drive.file.trim().is_empty() {
        return Err(Error::InvalidMetadata {
            path: config_path.to_owned(),
            reason: "drive file path must not be empty".to_owned(),
        });
    }
    validate_qemu_option_path(&drive.file, config_path, "drive file path")?;
    let raw = Path::new(&drive.file);
    validate_no_parent_traversal(raw, config_path)?;
    if raw.is_absolute() {
        if !drive.readonly {
            return Err(Error::InvalidMetadata {
                path: config_path.to_owned(),
                reason: format!(
                    "writable drive `{}` must be a relative path inside the machine folder",
                    drive.file
                ),
            });
        }
        if drive.media != DriveMedia::Cdrom
            || !has_allowed_extension(raw, ALLOWED_ABSOLUTE_MEDIA_EXTS)
        {
            return Err(Error::InvalidMetadata {
                path: config_path.to_owned(),
                reason: format!(
                    "absolute read-only drive `{}` must be a CD-ROM/media image (.iso, .img, .qcow2, .raw, .dmg, .fd, .rom, .bin); place disk files inside the machine folder",
                    drive.file
                ),
            });
        }
        validate_canonical_extension(
            raw,
            ALLOWED_ABSOLUTE_MEDIA_EXTS,
            config_path,
            "absolute read-only drive",
        )?;
        let resolved = raw.to_path_buf();
        if drive.format == DiskFormat::Qcow2 && resolved.is_file() {
            validate_qcow2_self_contained(&resolved, config_path)?;
        }
        return Ok(resolved);
    }
    let resolved = resolve_relative_in_folder(folder, &drive.file, config_path)?;
    if drive.format == DiskFormat::Qcow2 && resolved.is_file() {
        validate_qcow2_self_contained(&resolved, config_path)?;
    }
    Ok(resolved)
}

/// Ensures a QCOW2 image does not reference external backing or data files on
/// the host filesystem (matching `machine::install::qcow2`).
fn validate_qcow2_self_contained(path: &Path, config_path: &Path) -> Result<()> {
    const QCOW2_MAGIC: [u8; 4] = *b"QFI\xfb";
    const QCOW2_HEADER_V2_LEN: usize = 72;
    const QCOW2_HEADER_V3_INCOMPAT_END: usize = 80;
    /// QCOW2 v3 incompatible feature bit 2: external raw data file.
    const QCOW2_INCOMPAT_EXTERNAL_DATA_FILE: u64 = 1 << 2;

    let mut file = fs::File::open(path).map_err(|source| store::read_error(path, source))?;
    let mut header = [0u8; QCOW2_HEADER_V3_INCOMPAT_END];
    let mut filled = 0;
    while filled < header.len() {
        let n = file
            .read(&mut header[filled..])
            .map_err(|source| store::read_error(path, source))?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    if filled < QCOW2_HEADER_V2_LEN || header[0..4] != QCOW2_MAGIC {
        return Err(Error::InvalidMetadata {
            path: config_path.to_owned(),
            reason: format!(
                "drive `{}` is declared as qcow2 but does not have a valid QCOW2 header",
                path.display()
            ),
        });
    }
    let version = u32::from_be_bytes([header[4], header[5], header[6], header[7]]);
    if !matches!(version, 2 | 3) {
        return Err(Error::InvalidMetadata {
            path: config_path.to_owned(),
            reason: format!(
                "drive `{}` has unsupported QCOW2 version {version}",
                path.display()
            ),
        });
    }
    let backing_offset = u64::from_be_bytes([
        header[8], header[9], header[10], header[11], header[12], header[13], header[14],
        header[15],
    ]);
    let backing_size = u32::from_be_bytes([header[16], header[17], header[18], header[19]]);
    if backing_offset != 0 || backing_size != 0 {
        return Err(Error::InvalidMetadata {
            path: config_path.to_owned(),
            reason: format!(
                "QCOW2 drive `{}` uses a backing file, which is disallowed for host file isolation",
                path.display()
            ),
        });
    }
    if version >= 3 && filled >= QCOW2_HEADER_V3_INCOMPAT_END {
        let incompat = u64::from_be_bytes([
            header[72], header[73], header[74], header[75], header[76], header[77], header[78],
            header[79],
        ]);
        if incompat & QCOW2_INCOMPAT_EXTERNAL_DATA_FILE != 0 {
            return Err(Error::InvalidMetadata {
                path: config_path.to_owned(),
                reason: format!(
                    "QCOW2 drive `{}` uses an external data file, which is disallowed for host file isolation",
                    path.display()
                ),
            });
        }
    }
    Ok(())
}

pub fn resolve_relative_in_folder(
    folder: &Path,
    relative: &str,
    config_path: &Path,
) -> Result<PathBuf> {
    validate_qemu_option_path(relative, config_path, "path")?;
    let raw = Path::new(relative);
    if raw.is_absolute() {
        return Err(Error::InvalidMetadata {
            path: config_path.to_owned(),
            reason: format!("`{relative}` must be relative to the machine folder"),
        });
    }
    validate_no_parent_traversal(raw, config_path)?;
    // Reject symlinks on any existing component inside the machine folder so
    // an imported VM bundle cannot point a drive or NVRAM file outside `folder`.
    let mut cursor = folder.to_path_buf();
    for component in raw.components() {
        cursor.push(component);
        if let Ok(meta) = fs::symlink_metadata(&cursor)
            && meta.file_type().is_symlink()
        {
            return Err(Error::InvalidMetadata {
                path: config_path.to_owned(),
                reason: format!("path `{relative}` must not traverse or target a symlink"),
            });
        }
    }
    let joined = folder.join(raw);
    if joined.exists()
        && let (Ok(canon_folder), Ok(canon_target)) =
            (fs::canonicalize(folder), fs::canonicalize(&joined))
        && !canon_target.starts_with(&canon_folder)
    {
        return Err(Error::InvalidMetadata {
            path: config_path.to_owned(),
            reason: format!("path `{relative}` resolves outside the machine folder"),
        });
    }
    Ok(joined)
}

fn validate_no_parent_traversal(path: &Path, config_path: &Path) -> Result<()> {
    for component in path.components() {
        if matches!(component, Component::ParentDir) {
            return Err(Error::InvalidMetadata {
                path: config_path.to_owned(),
                reason: format!("path `{}` must not contain `..`", path.display()),
            });
        }
    }
    Ok(())
}

/// Strict allowlist of hardware/SMBIOS/boot QEMU flags permitted in `extra_args`.
///
/// Storage (`-drive`, `-blockdev`, `-fsdev`, `-virtfs`), networking (`-nic`,
/// `-netdev`, `-net`), chardevs (`-chardev`), display/control sockets (`-qmp`,
/// `-vnc`, `-display`, `-monitor`), and privilege flags must go through the
/// validated structured fields of `qemu.json` or remain owned by Sheprd.
const ALLOWED_VALUE_FLAGS: &[&str] = &[
    "-smbios",
    "-device",
    "-global",
    "-rtc",
    "-boot",
    "-uuid",
    "-acpitable",
];

const ALLOWED_BARE_FLAGS: &[&str] = &["-usb", "-no-hpet", "-no-reboot", "-no-shutdown"];

fn validate_extra_args(args: &[String], config_path: &Path) -> Result<()> {
    let invalid = |reason: String| Error::InvalidMetadata {
        path: config_path.to_owned(),
        reason,
    };
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg.contains('\0') || arg.contains('\n') || arg.contains('\r') {
            return Err(invalid(
                "extra_args entries must not contain control characters".to_owned(),
            ));
        }
        if ALLOWED_BARE_FLAGS.contains(&arg.as_str()) {
            i += 1;
            continue;
        }
        let (flag, inline_val) = match arg.split_once('=') {
            Some((f, v)) => (f, Some(v)),
            None => (arg.as_str(), None),
        };
        if !ALLOWED_VALUE_FLAGS.contains(&flag) {
            return Err(invalid(format!(
                "QEMU flag `{flag}` is not allowed in extra_args; use structured qemu.json fields"
            )));
        }
        let value = match inline_val {
            Some(v) => v,
            None => {
                i += 1;
                let Some(next) = args.get(i) else {
                    return Err(invalid(format!("QEMU flag `{flag}` is missing its value")));
                };
                if next.contains('\0') || next.contains('\n') || next.contains('\r') {
                    return Err(invalid(
                        "extra_args entries must not contain control characters".to_owned(),
                    ));
                }
                next.as_str()
            }
        };
        let lower = value.to_ascii_lowercase();
        for token in lower.split(',') {
            let trimmed = token.trim();
            if trimmed.contains("file=")
                || trimmed.contains("path=")
                || trimmed.contains("data=")
                || trimmed.contains("splash=")
                || trimmed.contains("romfile=")
                || trimmed.contains("mem-path=")
                || trimmed.contains("nvram=")
                || trimmed.contains("bios=")
                || trimmed.contains("fsdev=")
                || trimmed.contains("chardev=")
                || trimmed.contains("netdev=")
                || trimmed.contains("blockdev=")
            {
                return Err(invalid(format!(
                    "option `{trimmed}` is disallowed in extra_args to prevent host file or backend access"
                )));
            }
        }
        if flag == "-device" {
            let driver = lower
                .split(',')
                .find_map(|tok| tok.trim().strip_prefix("driver="))
                .or_else(|| lower.split(',').next().map(str::trim))
                .unwrap_or("");
            if driver == "loader"
                || driver == "guest-loader"
                || driver == "usb-host"
                || driver == "usb-mtp"
                || driver.starts_with("vfio-")
                || driver.starts_with("pci-assign")
                || driver.starts_with("xen-")
                || lower.contains("virtio-9p")
                || lower.contains("vhost-user")
                || lower.contains("virtio-fs")
            {
                return Err(invalid(format!(
                    "device `{value}` is disallowed in extra_args for host filesystem and device isolation"
                )));
            }
        }
        i += 1;
    }
    Ok(())
}

/// Reads and validates `qemu.json` from `folder`.
pub fn read_in(folder: &Path) -> Result<QemuCustomConfig> {
    let path = folder.join(FILE);
    let bytes = fs::read(&path).map_err(|source| store::read_error(&path, source))?;
    let config: QemuCustomConfig =
        serde_json::from_slice(&bytes).map_err(|source| Error::InvalidMetadata {
            path: path.clone(),
            reason: source.to_string(),
        })?;
    config.validate(folder)?;
    Ok(config)
}

/// Returns the file path of the first attached read-only CD-ROM ISO in `config`, if any.
pub fn attached_iso(config: &QemuCustomConfig) -> Option<&str> {
    config
        .drives
        .iter()
        .find(|drive| drive.media == DriveMedia::Cdrom && drive.readonly)
        .map(|drive| drive.file.as_str())
}

/// Attaches or replaces the read-only `.iso` CD-ROM drive in `folder/qemu.json`,
/// preserving every other drive and configuration field.
pub fn attach_iso_in(folder: &Path, iso: &Path) -> Result<QemuCustomConfig> {
    let config_path = folder.join(FILE);
    if !iso.is_file() {
        return Err(Error::Read {
            path: iso.to_owned(),
            source: std::io::Error::new(std::io::ErrorKind::NotFound, "ISO file not found"),
        });
    }
    if !has_allowed_extension(iso, &["iso"]) {
        return Err(Error::InvalidMetadata {
            path: config_path,
            reason: format!("installer image `{}` must be an .iso file", iso.display()),
        });
    }
    let canonical = fs::canonicalize(iso).map_err(|source| store::read_error(iso, source))?;
    if !has_allowed_extension(&canonical, &["iso"]) {
        return Err(Error::InvalidMetadata {
            path: config_path,
            reason: format!(
                "installer image `{}` resolves to `{}` which is not an .iso file",
                iso.display(),
                canonical.display()
            ),
        });
    }
    let iso_str = canonical
        .to_str()
        .ok_or_else(|| Error::InvalidMetadata {
            path: canonical.clone(),
            reason: "ISO path must be valid UTF-8".to_owned(),
        })?
        .to_owned();

    let mut config = read_in(folder)?;
    // When `drives` is empty or omitted in `qemu.json`, `args::build` attaches
    // `disk.img` automatically. Preserve that implicit primary disk before
    // adding a CD-ROM so attaching an ISO never hides the hard disk.
    if config.drives.is_empty() {
        config.drives.push(CustomDrive {
            file: store::DISK.to_owned(),
            format: DiskFormat::Raw,
            interface: DriveInterface::Virtio,
            media: DriveMedia::Disk,
            readonly: false,
        });
    }
    let drive = CustomDrive {
        file: iso_str,
        format: DiskFormat::Raw,
        interface: DriveInterface::Sata,
        media: DriveMedia::Cdrom,
        readonly: true,
    };
    if let Some(existing) = config
        .drives
        .iter_mut()
        .find(|d| d.media == DriveMedia::Cdrom && d.readonly)
    {
        *existing = drive;
    } else {
        config.drives.push(drive);
    }
    write_in(folder, &config)?;
    Ok(config)
}

/// Removes any attached read-only CD-ROM ISO drives from `folder/qemu.json`,
/// preserving primary disks and all other configuration fields.
pub fn eject_iso_in(folder: &Path) -> Result<QemuCustomConfig> {
    let mut config = read_in(folder)?;
    config
        .drives
        .retain(|drive| !(drive.media == DriveMedia::Cdrom && drive.readonly));
    write_in(folder, &config)?;
    Ok(config)
}

/// Atomically writes `qemu.json` into `folder`.
pub fn write_in(folder: &Path, config: &QemuCustomConfig) -> Result<()> {
    let path = folder.join(FILE);
    config.validate(folder)?;
    let write_error = |source| Error::Write {
        path: path.clone(),
        source,
    };
    let bytes = serde_json::to_vec_pretty(config).map_err(|source| write_error(source.into()))?;
    let mut partial = tempfile::NamedTempFile::new_in(folder).map_err(write_error)?;
    partial.write_all(&bytes).map_err(write_error)?;
    partial
        .persist(&path)
        .map(|_| ())
        .map_err(|error| write_error(error.error))
}

#[cfg(test)]
mod tests;
