//! Host filesystem checks before publication can move any live entry.

#[cfg(any(target_os = "linux", target_os = "macos"))]
use super::staging::{STAGING_PREFIX, STAGING_RANDOM_LEN, STAGING_SUFFIX};
use std::io;
use std::path::{Path, PathBuf};

#[cfg(target_os = "linux")]
use self::linux as host;
#[cfg(target_os = "macos")]
use self::macos as host;
#[cfg(windows)]
use self::windows as host;
#[cfg(any(target_os = "macos", windows))]
pub(super) use host::check_directory;

#[cfg(target_os = "linux")]
pub(super) use linux::Volume;
#[cfg(windows)]
pub(super) type Volume = [u16; 36];
#[cfg(not(any(target_os = "linux", windows)))]
pub(super) type Volume = u64;

pub(super) fn volume(path: &Path) -> io::Result<Volume> {
    host::volume(path)
}

pub(super) fn check_volume(staging: &Volume, endpoint: &Path) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    let same_volume = linux::same_volume(staging, endpoint)?;
    #[cfg(not(target_os = "linux"))]
    let same_volume = *staging == volume(endpoint)?;
    if !same_volume {
        return Err(io::Error::new(
            io::ErrorKind::CrossesDevices,
            "publication staging and destination are on different mounts or volumes",
        ));
    }
    Ok(())
}

pub(super) fn create_private_directory(parent: &Path) -> io::Result<PathBuf> {
    host::create_private_directory(parent)
}

/// Do not require a manifest rewrite for a retirement already known to
/// be impossible. A late failure of the move itself still retains the path.
#[cfg(target_os = "linux")]
pub(super) fn check_retirement(path: &Path) -> io::Result<()> {
    use rustix::fs::{Access, AtFlags, CWD, accessat};
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("missing stale parent"))?;
    accessat(
        CWD,
        parent,
        Access::WRITE_OK | Access::EXEC_OK,
        AtFlags::EACCESS,
    )?;
    Ok(())
}

#[cfg(any(target_os = "macos", windows))]
pub(super) use host::check_retirement;

#[cfg(windows)]
pub(super) use windows::check_blocker;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn check_blocker(path: &Path, _: bool) -> io::Result<()> {
    use rustix::fs::{Access, AtFlags, CWD, accessat};
    accessat(CWD, path, Access::WRITE_OK, AtFlags::EACCESS)?;
    // User attributes and resource forks can carry bytes beyond the
    // manifest's regular-file claim, even on an otherwise empty directory.
    let file = std::fs::File::open(path)?;
    for name in unix::names(&host::attribute_names(&file)?) {
        #[cfg(target_os = "macos")]
        let supported = name? == c"com.apple.provenance";
        #[cfg(target_os = "linux")]
        let supported = matches!(
            name?.to_bytes(),
            b"system.posix_acl_access" | b"system.posix_acl_default" | b"security.selinux"
        );
        if !supported {
            return Err(unsupported(
                "blocking output has untracked extended attributes",
            ));
        }
    }
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub(super) fn check_blocker(_: &Path, _: bool) -> io::Result<()> {
    Err(unsupported(
        "recoverable publication is unsupported on this host",
    ))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) use unix::prepare_replacement;

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) fn prepare_replacement(original: &Path, staged: &Path) -> io::Result<()> {
    host::prepare_replacement(original, staged)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) use host::prepare_new_file;

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) fn prepare_new_file(parent: &Path, staged: &Path) -> io::Result<()> {
    host::prepare_new_file(parent, staged)
}

fn unsupported(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, message)
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn read_only() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "existing output is read-only",
    )
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn staging_names() -> tempfile::Builder<'static, 'static> {
    let mut builder = tempfile::Builder::new();
    builder
        .prefix(STAGING_PREFIX)
        .suffix(STAGING_SUFFIX)
        .rand_bytes(STAGING_RANDOM_LEN);
    builder
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix {
    use super::{host, read_only, staging_names, unsupported};
    use rustix::fs::{self as native, Gid, Uid};
    use std::ffi::CStr;
    use std::fs::{self, File, Metadata, OpenOptions, Permissions};
    use std::io;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
    use std::path::Path;
    use tempfile::TempDir;

    pub(super) fn create_private_directory(parent: &Path) -> io::Result<TempDir> {
        let directory = staging_names()
            .permissions(Permissions::from_mode(0o700))
            .tempdir_in(parent)?;
        // The umask affects mkdir too. Restore owner access without exposing staging or
        // discarding directory setgid inheritance.
        let mode = fs::metadata(directory.path())?.mode() & 0o7777;
        let private_mode = 0o700 | (mode & 0o2000); // Preserve setgid on Linux.
        if mode != private_mode {
            fs::set_permissions(directory.path(), Permissions::from_mode(private_mode))?;
        }
        Ok(directory)
    }

    pub(in super::super) fn prepare_replacement(original: &Path, staged: &File) -> io::Result<()> {
        // A rename can succeed without write access to the file. Probe the old write contract
        // without truncating or changing the live file, even when running with extra privileges.
        let mut options = OpenOptions::new();
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        #[cfg(target_os = "macos")]
        options.write(true);
        #[cfg(target_os = "linux")]
        let filesystem = native::statfs(original)?.f_type;
        #[cfg(target_os = "linux")]
        if filesystem == libc::FUSE_SUPER_MAGIC as native::FsWord {
            return Err(unsupported(
                "FUSE write probes can modify the original during staging",
            ));
        } else if filesystem == libc::OVERLAYFS_SUPER_MAGIC as native::FsWord {
            if fs::metadata(original)?.mode() & 0o111 != 0 {
                return Err(unsupported(
                    "cannot probe an OverlayFS executable for write-open denial without copying it up",
                ));
            }
            // Even an untruncated write-open copies a lower-layer file up.
            // Check write authority separately and inspect metadata read-only.
            native::accessat(
                native::CWD,
                original,
                native::Access::WRITE_OK,
                native::AtFlags::EACCESS,
            )?;
            options.read(true);
        } else {
            options.write(true);
        }
        let original_file = options.open(original)?;
        let original_metadata = original_file.metadata()?;
        if original_metadata.permissions().readonly() {
            return Err(read_only());
        }
        #[cfg(target_os = "macos")]
        host::check_retirement(original)?;
        let staged_metadata = staged.metadata()?;

        set_ownership(
            staged,
            &staged_metadata,
            original_metadata.uid(),
            original_metadata.gid(),
        )?;
        let mode = original_metadata.mode() & 0o7777;
        if staged.metadata()?.mode() & 0o7777 != mode {
            staged.set_permissions(Permissions::from_mode(mode))?;
        }
        host::copy_metadata(&original_file, staged)?;
        if staged.metadata()?.mode() & 0o7777 != mode {
            return Err(unsupported(
                "the staged file did not retain the original Unix mode",
            ));
        }
        Ok(())
    }

    pub(super) fn names(bytes: &[u8]) -> impl Iterator<Item = io::Result<&CStr>> {
        bytes.split_inclusive(|&byte| byte == 0).map(|name| {
            CStr::from_bytes_with_nul(name).map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid extended attribute name",
                )
            })
        })
    }

    pub(super) fn set_ownership(
        file: &File,
        metadata: &Metadata,
        owner: u32,
        group: u32,
    ) -> io::Result<()> {
        let owner_change = (metadata.uid() != owner).then(|| Uid::from_raw(owner));
        let group_change = (metadata.gid() != group).then(|| Gid::from_raw(group));
        if owner_change.is_some() || group_change.is_some() {
            native::fchown(file, owner_change, group_change)?;
            let updated = file.metadata()?;
            if updated.uid() != owner || updated.gid() != group {
                return Err(unsupported(
                    "the staged file did not retain the required Unix ownership",
                ));
            }
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::unix::{self, names};
    use super::unsupported;
    use rustix::fs::{self as native, AtFlags, CWD, IFlags, Statx, StatxFlags, XattrFlags};
    use rustix::io::Errno;
    use std::ffi::CStr;
    use std::fs::{self, File};
    use std::io;
    use std::os::unix::fs::MetadataExt;
    use std::path::{Path, PathBuf};

    // Extents and inline data describe storage allocated for particular bytes, not file policy.
    const STORAGE_FLAGS: IFlags = IFlags::from_bits_retain(0x0008_0000 | 0x1000_0000);
    const SUPPORTED_FLAGS: IFlags = IFlags::NODUMP.union(IFlags::NOATIME).union(IFlags::SYNC);
    const PROJECT_INHERIT: u32 = 0x0200;

    pub(in super::super) struct Volume {
        mount: u64,
        device: (u32, u32),
        btrfs: bool,
    }

    pub(super) fn volume(path: &Path) -> io::Result<Volume> {
        let stat = mount_stat(path)?;
        Ok(Volume {
            mount: stat.stx_mnt_id,
            device: device(stat),
            btrfs: native::statfs(path)?.f_type == libc::BTRFS_SUPER_MAGIC as native::FsWord,
        })
    }

    pub(super) fn same_volume(staging: &Volume, endpoint: &Path) -> io::Result<bool> {
        let endpoint_stat = mount_stat(endpoint)?;
        // A bind mount can report the same device as its source, but crosses a mount boundary.
        if staging.mount != endpoint_stat.stx_mnt_id {
            return Ok(false);
        }
        // Btrfs assigns a device identity to the subvolume containing each inode. A rename
        // between subvolumes can fail even on one VFS mount. Do not apply this device comparison
        // to other filesystems: OverlayFS can report different devices on the same mount.
        if !staging.btrfs || staging.device == device(endpoint_stat) {
            return Ok(true);
        }
        let endpoint_parent = if u32::from(endpoint_stat.stx_mode) & libc::S_IFMT == libc::S_IFDIR {
            endpoint_stat
        } else {
            let parent = endpoint
                .parent()
                .ok_or_else(|| unsupported("a publication endpoint has no parent"))?;
            let parent = if parent.as_os_str().is_empty() {
                Path::new(".")
            } else {
                parent
            };
            mount_stat(parent)?
        };
        Ok(
            staging.mount == endpoint_parent.stx_mnt_id
                && staging.device == device(endpoint_parent),
        )
    }

    fn device(stat: Statx) -> (u32, u32) {
        (stat.stx_dev_major, stat.stx_dev_minor)
    }

    pub(super) fn mount_stat(path: &Path) -> io::Result<Statx> {
        let required = StatxFlags::MNT_ID | StatxFlags::TYPE;
        let stat = native::statx(CWD, path, AtFlags::empty(), required)?;
        if stat.stx_mask & required.bits() != required.bits() {
            return Err(unsupported(
                "Linux did not provide the mount ID and entry type needed for publication",
            ));
        }
        Ok(stat)
    }

    pub(super) fn create_private_directory(parent: &Path) -> io::Result<PathBuf> {
        Ok(unix::create_private_directory(parent)?.keep())
    }

    pub(in super::super) fn prepare_new_file(
        existing_parent: &Path,
        staged: &File,
        staging_parent: &Path,
    ) -> io::Result<()> {
        // The allocation-policy ioctls require a real directory descriptor,
        // not O_PATH. Refuse write/search-only parents rather than guess.
        let parent = File::open(existing_parent).map_err(|error| {
            if error.kind() == io::ErrorKind::PermissionDenied {
                unsupported("Linux needs directory read access to verify output inheritance")
            } else {
                error
            }
        })?;
        let staging_parent = File::open(staging_parent)?;
        // SELinux can transition on the final filename, even when directory labels agree.
        for file in [&parent, &staging_parent, staged] {
            if attribute(file, c"security.selinux")?.is_some() {
                return Err(unsupported(
                    "the destination's SELinux creation label cannot be determined in staging",
                ));
            }
        }
        if attribute(&parent, c"system.posix_acl_default")?
            != attribute(&staging_parent, c"system.posix_acl_default")?
        {
            return Err(unsupported(
                "the destination's default POSIX ACL differs from staging",
            ));
        }
        check_directory_policy(&parent, &staging_parent)?;
        let metadata = staged.metadata()?;
        let group = creation_group(&parent, &staging_parent, metadata.gid())?;
        unix::set_ownership(staged, &metadata, metadata.uid(), group)
    }

    fn check_directory_policy(parent: &File, staging_parent: &File) -> io::Result<()> {
        // Directory indexing is storage bookkeeping. DIRSYNC and TOPDIR only affect directories;
        // project inheritance is checked with its project ID, not as a bare legacy flag.
        const DIRECTORY_FLAGS: IFlags = IFlags::from_bits_retain(0x0000_1000) // FS_INDEX_FL
            .union(IFlags::DIRSYNC)
            .union(IFlags::TOPDIR)
            .union(IFlags::PROJECT_INHERIT);
        let parent_flags = inode_flags(parent)?.unwrap_or_else(IFlags::empty) - DIRECTORY_FLAGS;
        let staging_flags =
            inode_flags(staging_parent)?.unwrap_or_else(IFlags::empty) - DIRECTORY_FLAGS;
        if !(parent_flags | staging_flags)
            .difference(STORAGE_FLAGS | SUPPORTED_FLAGS)
            .is_empty()
            || parent_flags & SUPPORTED_FLAGS != staging_flags & SUPPORTED_FLAGS
        {
            return Err(unsupported(
                "the destination's directory inode policy cannot be reproduced in staging",
            ));
        }
        let inherited_policy = |file| {
            project_attributes(file).map(|policy| {
                policy.map(|mut policy| {
                    if policy.flags & PROJECT_INHERIT == 0 {
                        policy.project_id = 0;
                    }
                    policy
                })
            })
        };
        if inherited_policy(parent)? != inherited_policy(staging_parent)? {
            return Err(unsupported(
                "the destination's project or allocation inheritance differs from staging",
            ));
        }
        Ok(())
    }

    fn creation_group(parent: &File, staging_parent: &File, staged_group: u32) -> io::Result<u32> {
        let metadata = parent.metadata()?;
        let parent_group = metadata.gid();
        if metadata.mode() & libc::S_ISGID != 0 {
            return Ok(parent_group);
        }
        // SAFETY: the invalid group ID queries this thread's filesystem GID without changing it.
        let filesystem_group = unsafe { libc::setfsgid(u32::MAX) } as u32;
        if filesystem_group == u32::MAX {
            return Err(io::Error::last_os_error());
        }
        if parent_group == filesystem_group {
            return Ok(parent_group);
        }
        let staging_metadata = staging_parent.metadata()?;
        if staging_metadata.mode() & libc::S_ISGID == 0 {
            if staging_metadata.gid() == parent_group {
                return Ok(staged_group);
            }
            // A staged result distinguishes the two creation rules when the staging group's
            // candidates were different.
            if staging_metadata.gid() != filesystem_group && staged_group == filesystem_group {
                return Ok(filesystem_group);
            }
        }
        match native::fstatfs(parent)?.f_type {
            kind if kind == libc::TMPFS_MAGIC as native::FsWord
                || kind == libc::BTRFS_SUPER_MAGIC as native::FsWord =>
            {
                Ok(filesystem_group)
            }
            kind if kind == libc::EXT4_SUPER_MAGIC as native::FsWord => {
                // mountinfo can omit grpid when it is a superblock default. ext4's procfs
                // options report the active value even in that case.
                let stat = native::statx(parent, "", AtFlags::EMPTY_PATH, StatxFlags::empty())?;
                let device = fs::read_link(format!(
                    "/sys/dev/block/{}:{}",
                    stat.stx_dev_major, stat.stx_dev_minor
                ))?;
                let device = device
                    .file_name()
                    .ok_or_else(|| unsupported("cannot identify the ext4 filesystem"))?;
                let options = fs::read(Path::new("/proc/fs/ext4").join(device).join("options"))?;
                for option in options.split(|&byte| byte == b'\n') {
                    match option {
                        b"grpid" | b"bsdgroups" => return Ok(parent_group),
                        b"nogrpid" | b"sysvgroups" => return Ok(filesystem_group),
                        _ => {}
                    }
                }
                Err(unsupported(
                    "ext4 did not report its group inheritance option",
                ))
            }
            _ => Err(unsupported(
                "the destination's directory group inheritance could not be determined",
            )),
        }
    }

    pub(super) fn copy_metadata(original: &File, staged: &File) -> io::Result<()> {
        // Only flags that can be faithfully applied after writing are supported.
        let original_flags = inode_flags(original)?.unwrap_or_else(IFlags::empty);
        let staged_flags = inode_flags(staged)?.unwrap_or_else(IFlags::empty);
        if !(original_flags | staged_flags)
            .difference(STORAGE_FLAGS | SUPPORTED_FLAGS)
            .is_empty()
        {
            return Err(unsupported("the output has unsupported Linux inode flags"));
        }
        let flags = original_flags & SUPPORTED_FLAGS;
        if flags != staged_flags & SUPPORTED_FLAGS {
            let replacement_flags = (staged_flags - SUPPORTED_FLAGS) | flags;
            native::ioctl_setflags(staged, replacement_flags)?;
            if native::ioctl_getflags(staged)? & SUPPORTED_FLAGS != flags {
                return Err(unsupported(
                    "the staged file did not retain the original inode flags",
                ));
            }
        }
        if project_attributes(original)? != project_attributes(staged)? {
            return Err(unsupported(
                "the output's Linux project or allocation policy differs from staging",
            ));
        }

        let original_names = attribute_names(original)?;
        let staged_names = attribute_names(staged)?;
        for name in names(&staged_names) {
            let name = name?;
            if !names(&original_names).any(|entry| entry.is_ok_and(|entry| entry == name)) {
                if !copyable(name) {
                    return Err(unsupported(
                        "staging inherited an unsupported extended attribute",
                    ));
                }
                native::fremovexattr(staged, name)?;
            }
        }
        for name in names(&original_names) {
            let name = name?;
            let value = attribute(original, name)?;
            if !copyable(name) && name != c"security.selinux" {
                return Err(unsupported(
                    "the output has an unsupported extended attribute",
                ));
            }
            if value != attribute(staged, name)? {
                if !copyable(name) {
                    return Err(unsupported(
                        "the destination's security label differs from staging",
                    ));
                }
                let value =
                    value.ok_or_else(|| unsupported("a listed extended attribute disappeared"))?;
                native::fsetxattr(staged, name, &value, XattrFlags::empty())?;
                if attribute(staged, name)?.as_deref() != Some(value.as_slice()) {
                    return Err(unsupported(
                        "the staged file did not retain an extended attribute",
                    ));
                }
            }
        }
        Ok(())
    }

    fn copyable(name: &CStr) -> bool {
        name == c"system.posix_acl_access" || name.to_bytes().starts_with(b"user.")
    }

    pub(super) fn attribute_names(file: &File) -> io::Result<Vec<u8>> {
        let mut names = vec![0; native::flistxattr_query(file)?];
        let length = native::flistxattr(file, names.as_mut_slice())?;
        names.truncate(length);
        Ok(names)
    }

    fn attribute(file: &File, name: &CStr) -> io::Result<Option<Vec<u8>>> {
        let length = match native::fgetxattr_query(file, name) {
            Ok(length) => length,
            Err(Errno::NODATA) => return Ok(None),
            Err(Errno::OPNOTSUPP)
                if name == c"system.posix_acl_default" || name == c"security.selinux" =>
            {
                return Ok(None);
            }
            Err(error) => return Err(error.into()),
        };
        let mut value = vec![0; length];
        let length = native::fgetxattr(file, name, value.as_mut_slice())?;
        value.truncate(length);
        Ok(Some(value))
    }

    fn without_legacy_tmpfs_attributes<T>(
        file: &File,
        result: rustix::io::Result<T>,
    ) -> io::Result<Option<T>> {
        match result {
            Ok(attributes) => Ok(Some(attributes)),
            // Older tmpfs has neither file-attribute ioctl. Other filesystems and other failures
            // remain refusals, and modern tmpfs attributes are still checked when supported.
            Err(error @ (Errno::NOTTY | Errno::OPNOTSUPP)) => {
                if native::fstatfs(file)?.f_type == libc::TMPFS_MAGIC as native::FsWord {
                    Ok(None)
                } else {
                    Err(error.into())
                }
            }
            Err(error) => Err(error.into()),
        }
    }

    fn inode_flags(file: &File) -> io::Result<Option<IFlags>> {
        without_legacy_tmpfs_attributes(file, native::ioctl_getflags(file))
    }

    #[derive(PartialEq, Eq)]
    struct AllocationPolicy {
        flags: u32,
        project_id: u32,
        extent_size: u32,
        cow_extent_size: u32,
    }

    fn project_attributes(file: &File) -> io::Result<Option<AllocationPolicy>> {
        #[repr(C)]
        struct Fsxattr {
            flags: u32,
            extent_size: u32,
            extent_count: u32,
            project_id: u32,
            cow_extent_size: u32,
            padding: [u8; 8],
        }
        // SAFETY: FS_IOC_FSGETXATTR writes one Linux UAPI fsxattr to the supplied buffer.
        let attributes = unsafe {
            let getter = rustix::ioctl::Getter::<
                { libc::_IOR::<Fsxattr>(b'X' as u32, 31) as _ },
                Fsxattr,
            >::new();
            rustix::ioctl::ioctl(file, getter)
        };
        const FS_XFLAG_HASATTR: u32 = 0x8000_0000;
        let attributes = without_legacy_tmpfs_attributes(file, attributes)?;
        Ok(attributes.map(|attributes| AllocationPolicy {
            flags: attributes.flags & !FS_XFLAG_HASATTR,
            project_id: attributes.project_id,
            extent_size: attributes.extent_size,
            cow_extent_size: attributes.cow_extent_size,
        }))
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::unix::{self, names};
    use super::unsupported;
    use rustix::fs::{self as native, XattrFlags};
    use rustix::path::Arg;
    use std::ffi::{CStr, c_int, c_void};
    use std::fs::{self, File};
    use std::io;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::MetadataExt;
    use std::path::{Path, PathBuf};
    use std::ptr::{self, NonNull};

    // Darwin's extended access modes (sys/unistd.h). W_OK on a directory
    // demands both add rights even when just one entry type is involved.
    const ADD_FILE: c_int = 1 << 10;
    const SEARCH: c_int = 1 << 11;
    const DELETE: c_int = 1 << 12;
    const ADD_SUBDIRECTORY: c_int = 1 << 13;
    const DELETE_CHILD: c_int = 1 << 14;
    const FILE_INHERIT: c_int = 1 << 5;
    const DIRECTORY_INHERIT: c_int = 1 << 6;

    pub(super) fn volume(path: &Path) -> io::Result<u64> {
        Ok(fs::metadata(path)?.dev())
    }

    pub(in super::super) fn check_retirement(path: &Path) -> io::Result<()> {
        let directory = fs::metadata(path)?.is_dir();
        check_access(path, DELETE)?;
        check_restore(path, directory)
    }

    fn check_restore(path: &Path, directory: bool) -> io::Result<()> {
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::other("no output parent"))?;
        let right = if directory {
            ADD_SUBDIRECTORY
        } else {
            ADD_FILE
        };
        check_access(parent, right | SEARCH)
    }

    pub(in super::super) fn check_directory(path: &Path) -> io::Result<&Path> {
        let mut ancestor = path;
        loop {
            match fs::metadata(ancestor) {
                Ok(metadata) if metadata.is_dir() => break,
                Ok(_) => {}
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                    ) => {}
                Err(error) => return Err(error),
            }
            ancestor = ancestor
                .parent()
                .ok_or_else(|| io::Error::other("no existing macOS output directory"))?;
            if ancestor.as_os_str().is_empty() {
                ancestor = Path::new(".");
            }
        }
        if ancestor == path {
            return Ok(ancestor);
        }
        // A new directory without an inherited ACL relies on its parent for deletion.
        // The parent of the rest of the missing chain will be a directory we create.
        check_access(ancestor, ADD_SUBDIRECTORY | SEARCH | DELETE_CHILD)?;
        if let Some(acl) = Acl::directory(ancestor)?
            && acl.has_inheritance(DIRECTORY_INHERIT)?
        {
            return Err(unsupported(
                "an inheritable macOS ACL can prevent rollback from deleting a new directory",
            ));
        }
        Ok(ancestor)
    }

    fn check_access(path: &Path, rights: c_int) -> io::Result<()> {
        let path = if path.as_os_str().is_empty() {
            Path::new(".")
        } else {
            path
        };
        let path = path.into_c_str()?;
        // SAFETY: the path is NUL-terminated and the Darwin modes fit c_int.
        check_status(unsafe {
            libc::faccessat(libc::AT_FDCWD, path.as_ptr(), rights, libc::AT_EACCESS)
        })
    }

    pub(super) fn create_private_directory(parent: &Path) -> io::Result<PathBuf> {
        let directory = unix::create_private_directory(parent)?;
        // Darwin extended ACLs can grant access independently of 0700. Never put publication
        // material in the directory before removing and checking any inherited ACL.
        let file = File::open(directory.path())?;
        if Acl::get(&file)?.is_some() {
            set_acl(&file, None)?;
            if Acl::get(&file)?.is_some() {
                return Err(unsupported(
                    "the staging directory retained an inherited macOS ACL",
                ));
            }
        }
        Ok(directory.keep())
    }

    pub(in super::super) fn prepare_new_file(
        parent: &Path,
        staged: &File,
        _staging_parent: &Path,
    ) -> io::Result<()> {
        let existing_parent = check_directory(parent)?;
        if existing_parent == parent {
            // A non-inheritable ACL can allow installation yet deny unlink
            // during rollback. It cannot constrain a newly created parent.
            check_access(parent, ADD_FILE | SEARCH | DELETE_CHILD)?;
        }
        if let Some(acl) = Acl::directory(existing_parent)?
            && acl.has_inheritance(FILE_INHERIT)?
        {
            return Err(unsupported(
                "the destination has an inheritable macOS ACL that staging cannot reproduce",
            ));
        }
        // Darwin inherits the containing directory's group even without its setgid bit.
        let metadata = staged.metadata()?;
        unix::set_ownership(
            staged,
            &metadata,
            metadata.uid(),
            fs::metadata(existing_parent)?.gid(),
        )
    }

    pub(super) fn copy_metadata(original: &File, staged: &File) -> io::Result<()> {
        let original_flags = rustix::fs::fstat(original)?.st_flags;
        let staged_flags = rustix::fs::fstat(staged)?.st_flags;
        const SUPPORTED_FLAGS: u32 = libc::UF_NODUMP | libc::UF_HIDDEN;
        if (original_flags | staged_flags) & !SUPPORTED_FLAGS != 0 {
            return Err(unsupported("the output has unsupported macOS file flags"));
        }
        let original_names = attribute_names(original)?;
        let staged_names = attribute_names(staged)?;
        for name in names(&staged_names) {
            let name = name?;
            if name != c"com.apple.provenance"
                && !names(&original_names).any(|entry| entry.is_ok_and(|entry| entry == name))
            {
                native::fremovexattr(staged, name)?;
            }
        }
        for name in names(&original_names) {
            let name = name?;
            if name == c"com.apple.provenance" {
                // Gatekeeper assigns provenance to the new inode. It is not transferable user
                // metadata; trying to set it fails even on ordinary local generated files.
                continue;
            }
            if matches!(
                name.to_bytes(),
                b"com.apple.decmpfs" | b"com.apple.ResourceFork" | b"com.apple.macl"
            ) {
                return Err(unsupported(
                    "the output has an unsupported macOS extended attribute",
                ));
            }
            let value = attribute(original, name)?;
            native::fsetxattr(staged, name, &value, XattrFlags::empty())?;
            if attribute(staged, name)? != value {
                return Err(unsupported(
                    "the staged file did not retain an extended attribute",
                ));
            }
        }
        if rustix::fs::fstat(staged)?.st_flags != original_flags {
            // SAFETY: staged owns the open file descriptor; fchflags changes just file flags.
            check_status(unsafe { libc::fchflags(staged.as_raw_fd(), original_flags) })?;
            if rustix::fs::fstat(staged)?.st_flags != original_flags {
                return Err(unsupported(
                    "the staged file did not retain the original macOS file flags",
                ));
            }
        }
        let original_acl = Acl::get(original)?;
        let expected = acl_bytes(original_acl.as_ref())?;
        if acl_bytes(Acl::get(staged)?.as_ref())? != expected {
            set_acl(staged, original_acl.as_ref())?;
            if acl_bytes(Acl::get(staged)?.as_ref())? != expected {
                return Err(unsupported(
                    "the staged file did not retain the original macOS ACL",
                ));
            }
        }
        Ok(())
    }

    pub(super) fn attribute_names(file: &File) -> io::Result<Vec<u8>> {
        let get = |buffer: *mut u8, length| {
            // SAFETY: The buffer is either NULL with length zero or writable for length bytes.
            unsafe {
                libc::flistxattr(
                    file.as_raw_fd(),
                    buffer.cast(),
                    length,
                    libc::XATTR_SHOWCOMPRESSION,
                )
            }
        };
        let mut names = vec![0; checked_length(get(ptr::null_mut(), 0))?];
        let length = checked_length(get(names.as_mut_ptr(), names.len()))?;
        names.truncate(length);
        Ok(names)
    }

    fn attribute(file: &File, name: &CStr) -> io::Result<Vec<u8>> {
        let length = native::fgetxattr_query(file, name)?;
        if length > 1024 * 1024 {
            return Err(unsupported(
                "the output has a macOS extended attribute larger than 1 MiB",
            ));
        }
        let mut value = vec![0; length];
        let length = native::fgetxattr(file, name, value.as_mut_slice())?;
        value.truncate(length);
        Ok(value)
    }

    // These narrow declarations are Darwin libSystem's extended ACL API, not POSIX ACLs.
    unsafe extern "C" {
        fn acl_get_fd(fd: c_int) -> *mut c_void;
        fn acl_get_file(path: *const libc::c_char, kind: c_int) -> *mut c_void;
        fn acl_set_fd(fd: c_int, acl: *mut c_void) -> c_int;
        fn acl_free(acl: *mut c_void) -> c_int;
        fn acl_size(acl: *mut c_void) -> isize;
        fn acl_copy_ext(buffer: *mut c_void, acl: *mut c_void, length: isize) -> isize;
        fn acl_get_entry(acl: *mut c_void, entry_id: c_int, entry: *mut *mut c_void) -> c_int;
        fn acl_get_flagset_np(entry: *mut c_void, flags: *mut *mut c_void) -> c_int;
        fn acl_get_flag_np(flags: *mut c_void, flag: c_int) -> c_int;
    }

    struct Acl(NonNull<c_void>);

    impl Acl {
        fn get(file: &File) -> io::Result<Option<Self>> {
            // SAFETY: file owns its descriptor and acl_get_fd returns an owned ACL on success.
            Self::from_result(unsafe { acl_get_fd(file.as_raw_fd()) })
        }

        fn directory(path: &Path) -> io::Result<Option<Self>> {
            const ACL_TYPE_EXTENDED: c_int = 0x100;
            let path = path.into_c_str()?;
            // SAFETY: NUL-terminated path; success returns the same owned ACL as acl_get_fd.
            Self::from_result(unsafe { acl_get_file(path.as_ptr(), ACL_TYPE_EXTENDED) })
        }

        fn from_result(acl: *mut c_void) -> io::Result<Option<Self>> {
            if let Some(acl) = NonNull::new(acl) {
                return Ok(Some(Self(acl)));
            }
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::ENOENT) {
                return Ok(None);
            }
            Err(error)
        }

        fn has_inheritance(&self, right: c_int) -> io::Result<bool> {
            const ACL_FIRST_ENTRY: c_int = 0;
            const ACL_NEXT_ENTRY: c_int = -1;
            let mut which = ACL_FIRST_ENTRY;
            loop {
                let mut entry = ptr::null_mut();
                // SAFETY: the ACL is owned by self and each output points into that ACL.
                if unsafe { acl_get_entry(self.0.as_ptr(), which, &mut entry) } != 0 {
                    let error = io::Error::last_os_error();
                    return if error.raw_os_error() == Some(libc::EINVAL) {
                        Ok(false)
                    } else {
                        Err(error)
                    };
                }
                let mut flags = ptr::null_mut();
                check_status(unsafe { acl_get_flagset_np(entry, &mut flags) })?;
                match unsafe { acl_get_flag_np(flags, right) } {
                    0 => {}
                    1 => return Ok(true),
                    _ => return Err(io::Error::last_os_error()),
                }
                which = ACL_NEXT_ENTRY;
            }
        }
    }

    impl Drop for Acl {
        fn drop(&mut self) {
            // SAFETY: the ACL was allocated by acl_get_fd and is freed only here.
            unsafe { acl_free(self.0.as_ptr()) };
        }
    }

    fn acl_bytes(acl: Option<&Acl>) -> io::Result<Option<Vec<u32>>> {
        let Some(acl) = acl else { return Ok(None) };
        // SAFETY: acl owns the input; the portable external representation fits acl_size bytes.
        let length = checked_length(unsafe { acl_size(acl.0.as_ptr()) })?;
        // Darwin casts the output buffer to its 32-bit-aligned kauth_filesec structure.
        let mut bytes = vec![0; length.div_ceil(size_of::<u32>())];
        checked_length(unsafe {
            acl_copy_ext(bytes.as_mut_ptr().cast(), acl.0.as_ptr(), length as isize)
        })?;
        Ok(Some(bytes))
    }

    fn set_acl(file: &File, acl: Option<&Acl>) -> io::Result<()> {
        // _FILESEC_REMOVE_ACL, the documented Darwin sentinel for clearing an ACL.
        let remove_acl = ptr::without_provenance_mut(1);
        let acl = acl.map_or(remove_acl, |acl| acl.0.as_ptr());
        // SAFETY: pass the native remove sentinel or a live ACL allocated by acl_get_fd.
        check_status(unsafe { acl_set_fd(file.as_raw_fd(), acl) })
    }

    fn checked_length(result: isize) -> io::Result<usize> {
        usize::try_from(result).map_err(|_| io::Error::last_os_error())
    }

    fn check_status(result: c_int) -> io::Result<()> {
        if result == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

#[cfg(windows)]
mod windows {
    use super::super::staging::{
        WINDOWS_STAGING_PREFIX, WINDOWS_STAGING_RANDOM_LEN, WINDOWS_STAGING_SUFFIX,
    };
    use super::{read_only, unsupported};
    use std::ffi::c_void;
    use std::fs::{self, File, OpenOptions};
    use std::io;
    use std::mem::{offset_of, size_of};
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::path::{Path, PathBuf};
    use std::ptr::{self, NonNull};
    use std::slice;
    use windows_sys::Win32::Foundation::{
        ERROR_INSUFFICIENT_BUFFER, ERROR_MORE_DATA, ERROR_NO_TOKEN, HANDLE, LocalFree, NTSTATUS,
        RtlNtStatusToDosError, STATUS_SUCCESS,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
        SE_FILE_OBJECT,
    };
    use windows_sys::Win32::Security::{
        ACE_HEADER, ACL, ACL_SIZE_INFORMATION, ATTRIBUTE_SECURITY_INFORMATION, AccessCheck,
        AclSizeInformation, CreatePrivateObjectSecurityEx, DACL_SECURITY_INFORMATION,
        DestroyPrivateObjectSecurity, DuplicateToken, EqualSid, GENERIC_MAPPING,
        GROUP_SECURITY_INFORMATION, GetAce, GetAclInformation, GetSecurityDescriptorControl,
        GetSecurityDescriptorDacl, GetSecurityDescriptorGroup, GetSecurityDescriptorOwner,
        GetSecurityDescriptorSacl, LABEL_SECURITY_INFORMATION, NO_PROPAGATE_INHERIT_ACE,
        OWNER_SECURITY_INFORMATION, PRIVILEGE_SET, PSECURITY_DESCRIPTOR, PSID,
        SCOPE_SECURITY_INFORMATION, SE_DACL_AUTO_INHERIT_REQ, SE_DACL_AUTO_INHERITED,
        SE_DACL_PROTECTED, SECURITY_ATTRIBUTES, SEF_DACL_AUTO_INHERIT, SecurityIdentification,
        SetSecurityDescriptorControl, TOKEN_DUPLICATE, TOKEN_QUERY,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateDirectoryW, DELETE, FILE_ADD_FILE, FILE_ADD_SUBDIRECTORY, FILE_ALL_ACCESS,
        FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_COMPRESSED, FILE_ATTRIBUTE_ENCRYPTED,
        FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_NOT_CONTENT_INDEXED,
        FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_SYSTEM, FILE_BASIC_INFO, FILE_DELETE_CHILD,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
        FILE_NAME_OPENED, FILE_READ_ATTRIBUTES, FILE_STREAM_INFO, FILE_WRITE_ATTRIBUTES,
        FileBasicInfo, FileStreamInfo, GetFileInformationByHandleEx, GetFinalPathNameByHandleW,
        GetVolumeInformationByHandleW, READ_CONTROL, SetFileInformationByHandle, VOLUME_NAME_GUID,
        WRITE_DAC, WRITE_OWNER,
    };
    use windows_sys::Win32::System::SystemServices::FILE_PERSISTENT_ACLS;
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentThread, OpenProcessToken, OpenThreadToken,
    };

    const DISCRETIONARY_SECURITY: u32 =
        OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
    // Read the documented unprivileged SACL access policy. Privileged audit ACEs are outside v1.
    const ACCESS_POLICY: u32 =
        LABEL_SECURITY_INFORMATION | ATTRIBUTE_SECURITY_INFORMATION | SCOPE_SECURITY_INFORMATION;
    const UNSUPPORTED_NEW_FILE_ATTRIBUTES: u32 = FILE_ATTRIBUTE_COMPRESSED
        | FILE_ATTRIBUTE_ENCRYPTED
        | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED
        | windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_INTEGRITY_STREAM
        | windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NO_SCRUB_DATA;
    const FILE_ACCESS_MAPPING: GENERIC_MAPPING = GENERIC_MAPPING {
        GenericRead: FILE_GENERIC_READ,
        GenericWrite: FILE_GENERIC_WRITE,
        GenericExecute: FILE_GENERIC_EXECUTE,
        GenericAll: FILE_ALL_ACCESS,
    };

    #[repr(C)]
    #[derive(Default)]
    struct IoStatusBlock {
        // The native union holds either an NTSTATUS (i32) or a pointer.
        _status_or_pointer: usize,
        information: usize,
    }

    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtQueryInformationFile(
            file: HANDLE,
            status: *mut IoStatusBlock,
            information: *mut c_void,
            length: u32,
            class: i32,
        ) -> NTSTATUS;

        fn NtSetSecurityObject(
            file: HANDLE,
            information: u32,
            descriptor: PSECURITY_DESCRIPTOR,
        ) -> NTSTATUS;

        #[cfg(test)]
        fn NtSetEaFile(
            file: HANDLE,
            status: *mut IoStatusBlock,
            entries: *const c_void,
            length: u32,
        ) -> NTSTATUS;
    }

    pub(super) fn volume(path: &Path) -> io::Result<[u16; 36]> {
        let file = directory_or_file(path, 0)?;
        let mut local = [0_u16; 260];
        let mut allocated = Vec::new();
        let mut buffer = &mut local[..];
        // A volume GUID identifies local mounted volumes even when drive letters or serials alias.
        let volume_path = loop {
            // SAFETY: file owns the handle and buffer is writable for its declared length.
            let length = unsafe {
                GetFinalPathNameByHandleW(
                    file.as_raw_handle(),
                    buffer.as_mut_ptr(),
                    buffer.len() as u32,
                    VOLUME_NAME_GUID | FILE_NAME_OPENED,
                )
            } as usize;
            if length == 0 {
                return Err(io::Error::last_os_error());
            }
            if length < buffer.len() {
                break &buffer[..length];
            }
            allocated.resize(length + 1, 0);
            buffer = &mut allocated;
        };
        let prefix = r"\\?\Volume{";
        let Some((native_prefix, volume_path)) = volume_path.split_at_checked(prefix.len()) else {
            return Err(unsupported("Windows did not return a local volume GUID"));
        };
        if !native_prefix.iter().copied().eq(prefix.encode_utf16()) {
            return Err(unsupported("Windows did not return a local volume GUID"));
        }
        let mut guid = [0; 36];
        let Some((identifier, suffix)) = volume_path.split_at_checked(guid.len()) else {
            return Err(unsupported("Windows returned an incomplete volume GUID"));
        };
        if !suffix.starts_with(&[b'}' as u16, b'\\' as u16]) {
            return Err(unsupported("Windows did not return a local volume GUID"));
        }
        for (&unit, result) in identifier.iter().zip(&mut guid) {
            *result = if (b'A' as u16..=b'F' as u16).contains(&unit) {
                unit + u16::from(b'a' - b'A')
            } else {
                unit
            };
        }
        Ok(guid)
    }

    pub(super) fn create_private_directory(parent: &Path) -> io::Result<PathBuf> {
        let parent = fs::canonicalize(parent)?;
        let handle = directory_or_file(&parent, FILE_READ_ATTRIBUTES)?;
        let mut features = 0;
        // SAFETY: handle and the sole requested output are valid for the duration of the call.
        check(unsafe {
            GetVolumeInformationByHandleW(
                handle.as_raw_handle(),
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                &mut features,
                ptr::null_mut(),
                0,
            )
        })?;
        if features & FILE_PERSISTENT_ACLS == 0 {
            return Err(unsupported(
                "the Windows volume cannot enforce a private staging ACL",
            ));
        }

        // Windows has no 0700 mode. Set a protected owner-only DACL atomically with creation.
        let descriptor = Descriptor::from_sddl("D:P(A;OICI;FA;;;OW)")?;
        // A valid, uppercase 8.3 leaf needs no alternate spelling in native watch events.
        // Tempfile retries exclusive creates; the caller owns cleanup of the actual path.
        let directory = tempfile::Builder::new()
            .prefix(WINDOWS_STAGING_PREFIX)
            .suffix(WINDOWS_STAGING_SUFFIX)
            .rand_bytes(WINDOWS_STAGING_RANDOM_LEN)
            .disable_cleanup(true)
            .make_in(parent, |path| {
                // Tempfile always supplies a nonempty generated leaf.
                let leaf = path.file_name().expect("tempfile supplies a leaf");
                let path = path.with_file_name(leaf.to_ascii_uppercase());
                descriptor.create_directory(&path)?;
                Ok(path)
            })?;
        Ok(directory.into_file())
    }

    pub(in super::super) fn check_blocker(path: &Path, directory: bool) -> io::Result<()> {
        use windows_sys::Win32::Foundation::{ERROR_HANDLE_EOF, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::Storage::FileSystem::{
            FindClose, FindFirstStreamW, FindStreamInfoStandard, WIN32_FIND_STREAM_DATA,
        };

        let handle = directory_or_file(path, FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE)?;
        check_extended_attributes(&handle)?;
        if !directory {
            return check_unnamed_data_stream(&handle);
        }

        // Directories have no unnamed data stream. Any stream invisible
        // to read_dir is evidence against exclusive retirement.
        let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut data = WIN32_FIND_STREAM_DATA::default();
        // SAFETY: name is NUL terminated and data is writable for this call.
        let search = unsafe {
            FindFirstStreamW(
                name.as_ptr(),
                FindStreamInfoStandard,
                ptr::from_mut(&mut data).cast(),
                0,
            )
        };
        if search != INVALID_HANDLE_VALUE {
            // SAFETY: a successful search gives us one owned find handle.
            unsafe { FindClose(search) };
            return Err(unsupported("blocking directory has a named data stream"));
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_HANDLE_EOF as i32) {
            Ok(())
        } else {
            Err(error)
        }
    }

    pub(in super::super) fn check_retirement(path: &Path) -> io::Result<()> {
        let file = directory_or_file(path, DELETE | FILE_READ_ATTRIBUTES)?;
        let metadata = file.metadata()?;
        if metadata.is_file() && metadata.permissions().readonly() {
            return Err(read_only());
        }
        check_restore(path, metadata.is_dir())
    }

    fn check_restore(path: &Path, directory: bool) -> io::Result<()> {
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::other("no output parent"))?;
        let right = if directory {
            FILE_ADD_SUBDIRECTORY
        } else {
            FILE_ADD_FILE
        };
        let parent = directory_or_file(parent, right | READ_CONTROL)?;
        // Directory handles use backup semantics. Also verify the normal DACL grant
        // so a caller with backup/restore privileges does not bypass a rename refusal.
        let security = Descriptor::get(&parent, DISCRETIONARY_SECURITY)?;
        let token = effective_token()?;
        let client = impersonation_token(&token)?;
        if !security.allows(&client, right)? {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the destination's Windows ACL would prevent restoring the original output",
            ));
        }
        Ok(())
    }

    pub(super) fn prepare_replacement(original: &Path, staged: &Path) -> io::Result<()> {
        let original_file = OpenOptions::new()
            .access_mode(FILE_GENERIC_WRITE | DELETE | READ_CONTROL | FILE_READ_ATTRIBUTES)
            .open(original)?;
        // DELETE in that open is essential: sharing may permit writes while preventing rename.
        let attributes = original_file.metadata()?.file_attributes();
        if attributes & FILE_ATTRIBUTE_READONLY != 0 {
            return Err(read_only());
        }
        check_restore(original, false)?;
        const SUPPORTED: u32 = FILE_ATTRIBUTE_ARCHIVE
            | FILE_ATTRIBUTE_HIDDEN
            | FILE_ATTRIBUTE_SYSTEM
            | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED
            | FILE_ATTRIBUTE_NORMAL;
        if attributes & !SUPPORTED != 0 {
            return Err(unsupported(
                "the output has unsupported Windows file attributes",
            ));
        }
        check_unnamed_data_stream(&original_file)?;
        check_extended_attributes(&original_file)?;

        let staged = open_staged(staged)?;
        let staged_attributes = staged.metadata()?.file_attributes();
        if staged_attributes & !SUPPORTED != 0 {
            return Err(unsupported(
                "the staged file has unsupported Windows file attributes",
            ));
        }
        if attributes != staged_attributes {
            let basic = FILE_BASIC_INFO {
                FileAttributes: attributes,
                ..Default::default()
            };
            // SAFETY: basic and the owned handle satisfy the fixed-size FileBasicInfo call.
            check(unsafe {
                SetFileInformationByHandle(
                    staged.as_raw_handle(),
                    FileBasicInfo,
                    ptr::from_ref(&basic).cast(),
                    size_of::<FILE_BASIC_INFO>() as u32,
                )
            })?;
            if staged.metadata()?.file_attributes() != attributes {
                return Err(unsupported(
                    "the staged file did not retain the original Windows attributes",
                ));
            }
        }
        let original_security =
            Descriptor::get(&original_file, DISCRETIONARY_SECURITY | ACCESS_POLICY)?;
        let staged_security = Descriptor::get(&staged, DISCRETIONARY_SECURITY | ACCESS_POLICY)?;
        if original_security.policy()? != staged_security.policy()? {
            return Err(unsupported(
                "the output's Windows access policy differs from staging",
            ));
        }
        apply_security(
            &staged,
            original_security,
            &staged_security,
            #[cfg(test)]
            Some(&original_file),
        )
    }

    pub(super) fn prepare_new_file(parent: &Path, staged: &Path) -> io::Result<()> {
        prepare_inheritance(parent, Some(staged))
    }

    pub(in super::super) fn check_directory(path: &Path) -> io::Result<()> {
        prepare_inheritance(path, None)
    }

    fn prepare_inheritance(parent: &Path, staged: Option<&Path>) -> io::Result<()> {
        let mut ancestor = parent;
        let mut missing_directories = 0;
        let ancestor_metadata = loop {
            match fs::metadata(ancestor) {
                Ok(metadata) if metadata.is_dir() => break metadata,
                Ok(_) => {}
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                    ) => {}
                Err(error) => return Err(error),
            }
            ancestor = ancestor
                .parent()
                .ok_or_else(|| io::Error::other("no existing Windows output directory"))?;
            missing_directories += 1;
        };
        if missing_directories == 0 && staged.is_none() {
            return Ok(());
        }
        if ancestor_metadata.file_attributes() & UNSUPPORTED_NEW_FILE_ATTRIBUTES != 0 {
            return Err(unsupported(
                "the destination has unsupported Windows file attribute inheritance",
            ));
        }
        let directory = directory_or_file(ancestor, READ_CONTROL)?;
        let mut parent_security =
            Descriptor::get(&directory, DISCRETIONARY_SECURITY | ACCESS_POLICY)?;
        if parent_security.policy()?.is_some() || parent_security.has_limited_inheritance()? {
            return Err(unsupported(
                "the destination's Windows ACL inheritance cannot be reproduced",
            ));
        }
        // A rename doesn't supply destination inheritance. Derive each missing directory and
        // the leaf as if the effective creator had created them in place.
        let token = effective_token()?;
        let client = impersonation_token(&token)?;
        for _ in 0..missing_directories {
            let child = parent_security.inherit(&token, true)?;
            if !child.allows(&client, DELETE)?
                && !parent_security.allows(&client, FILE_DELETE_CHILD)?
            {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "the destination's Windows ACL would prevent rollback from deleting a new directory",
                ));
            }
            parent_security = child;
        }
        let Some(staged) = staged else {
            return Ok(());
        };
        let staged = open_staged(staged)?;
        if staged.metadata()?.file_attributes() & UNSUPPORTED_NEW_FILE_ATTRIBUTES != 0 {
            return Err(unsupported(
                "the staged file inherited unsupported Windows file attributes",
            ));
        }
        let expected = parent_security.inherit(&token, false)?;
        // The staging parent can permit the install even when rollback could not remove the
        // new file. Windows accepts DELETE on the file or FILE_DELETE_CHILD on its parent.
        if !expected.allows(&client, DELETE)?
            && !parent_security.allows(&client, FILE_DELETE_CHILD)?
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the destination's Windows ACL would prevent rollback from deleting the new file",
            ));
        }
        let actual = Descriptor::get(&staged, DISCRETIONARY_SECURITY | ACCESS_POLICY)?;
        if actual.policy()?.is_some() {
            return Err(unsupported(
                "the staged file has a Windows access policy not inherited from the destination",
            ));
        }
        apply_security(
            &staged,
            expected,
            &actual,
            #[cfg(test)]
            None,
        )
    }

    fn check_unnamed_data_stream(file: &File) -> io::Result<()> {
        const DEFAULT_STREAM: &[u8] = b":\0:\0$\0D\0A\0T\0A\0";
        const NAME_START: usize = offset_of!(FILE_STREAM_INFO, StreamName);
        const NAME_END: usize = NAME_START + DEFAULT_STREAM.len();

        // Enough space for the unnamed ::$DATA stream and its header, not for a second stream.
        #[repr(align(8))]
        struct StreamBuffer([u8; NAME_END.next_multiple_of(8)]);
        let mut buffer = StreamBuffer([0; NAME_END.next_multiple_of(8)]);
        let alternate_stream = || unsupported("the output has an alternate Windows data stream");
        // SAFETY: the complete buffer is 8-byte aligned and writable for the declared length.
        let result = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileStreamInfo,
                buffer.0.as_mut_ptr().cast(),
                buffer.0.len() as u32,
            )
        };
        if result == 0 {
            let error = io::Error::last_os_error();
            if matches!(
                error.raw_os_error().map(|code| code as u32),
                Some(ERROR_MORE_DATA | ERROR_INSUFFICIENT_BUFFER)
            ) {
                return Err(alternate_stream());
            }
            return Err(error);
        }
        let length = (DEFAULT_STREAM.len() as u32).to_le_bytes();
        if !buffer.0.starts_with(&[0; 4])
            || buffer.0.get(4..8) != Some(length.as_slice())
            || buffer.0.get(NAME_START..NAME_END) != Some(DEFAULT_STREAM)
        {
            return Err(alternate_stream());
        }
        Ok(())
    }

    fn check_extended_attributes(file: &File) -> io::Result<()> {
        // FileEaInformation returns a FILE_EA_INFORMATION containing just the byte count.
        const FILE_EA_INFORMATION_CLASS: i32 = 7;
        let mut status = IoStatusBlock::default();
        let mut ea_size = 0_u32;
        // SAFETY: prepare_replacement opens a synchronous file handle. Both outputs have the
        // native alignment and size and remain live until the query completes.
        check_nt_status(unsafe {
            NtQueryInformationFile(
                file.as_raw_handle(),
                &mut status,
                ptr::from_mut(&mut ea_size).cast(),
                size_of::<u32>() as u32,
                FILE_EA_INFORMATION_CLASS,
            )
        })?;
        if status.information != size_of::<u32>() {
            return Err(unsupported(
                "Windows did not report the size of the file's extended attributes",
            ));
        }
        if ea_size != 0 {
            return Err(unsupported("the output has Windows extended attributes"));
        }
        Ok(())
    }

    fn apply_security(
        staged: &File,
        original: Descriptor,
        current: &Descriptor,
        #[cfg(test)] original_file: Option<&File>,
    ) -> io::Result<()> {
        #[cfg(test)]
        let original_d = original_file.and_then(|file| {
            dacl_trace::views("original", file, &original, DISCRETIONARY_SECURITY, None)
        });
        let mut changes = 0;
        let owner = original.owner()?;
        if !same_sid(owner, current.owner()?) {
            changes |= OWNER_SECURITY_INFORMATION;
        }
        let group = original.group()?;
        if !same_sid(group, current.group()?) {
            changes |= GROUP_SECURITY_INFORMATION;
        }
        let expected_control = original.dacl_control()?;
        #[cfg(test)]
        let expected_flags = TestDaclFlags::read(&original);
        let entries = original.dacl()?.entries()?;
        if entries != current.dacl()?.entries()? || expected_control != current.dacl_control()? {
            changes |= DACL_SECURITY_INFORMATION;
            // [MS-DTYP] 2.4.6: replaying a stored auto-inherited DACL requires both DI and
            // DC. Windows consumes DC on write, so a queried descriptor lacks that request.
            // Change only the request bit on our owned copy, never the leaf's protection.
            if expected_control & SE_DACL_AUTO_INHERITED != 0 {
                // SAFETY: the descriptor owns writable control bits disjoint from the ACEs.
                check(unsafe {
                    SetSecurityDescriptorControl(
                        original.raw(),
                        SE_DACL_AUTO_INHERIT_REQ,
                        SE_DACL_AUTO_INHERIT_REQ,
                    )
                })?;
            }
        }
        if changes == 0 {
            return Ok(());
        }
        #[cfg(test)]
        let submitted_flags = TestDaclFlags::read(&original);
        #[cfg(test)]
        {
            dacl_trace::log(format_args!(
                "DACL expected={expected_flags:?} submitted={submitted_flags:?} changes={changes:#x}"
            ));
            let _ = dacl_trace::views("before", staged, current, DISCRETIONARY_SECURITY, None);
        }
        // Set the leaf descriptor as-is rather than asking SetSecurityInfo to recompute inheritance
        // against the private staging parent. The selected fields exclude the SACL.
        // SAFETY: the staged handle and source descriptor are live.
        check_nt_status(unsafe {
            NtSetSecurityObject(staged.as_raw_handle(), changes, original.raw())
        })?;
        let actual = Descriptor::get(staged, DISCRETIONARY_SECURITY)?;
        #[cfg(test)]
        {
            let _ = dacl_trace::views(
                "after",
                staged,
                &actual,
                DISCRETIONARY_SECURITY | ACCESS_POLICY,
                Some(&original),
            );
            if let Some(source) = original_d {
                dacl_trace::difference("original D vs after D", &source, &actual);
            }
        }
        if !same_sid(owner, actual.owner()?) {
            return Err(unsupported(
                "the staged file did not retain the Windows owner",
            ));
        }
        if !same_sid(group, actual.group()?) {
            return Err(unsupported(
                "the staged file did not retain the Windows group",
            ));
        }
        if entries != actual.dacl()?.entries()? {
            #[cfg(test)]
            dacl_trace::difference("submitted vs after", &original, &actual);
            return Err(unsupported(
                "the staged file did not retain the Windows DACL entries",
            ));
        }
        #[cfg(test)]
        let report_readback = |outcome: &str| {
            // Compare the same handle under both query masks without changing the verdict.
            let policy_view = Descriptor::get(staged, DISCRETIONARY_SECURITY | ACCESS_POLICY)
                .and_then(|descriptor| TestDaclFlags::read(&descriptor));
            eprintln!(
                "Windows staged DACL {outcome}: expected={expected_flags:?} \
                 before={:?} submitted={submitted_flags:?} observed(discretionary)={:?} \
                 observed(discretionary+policy)={policy_view:?} changes={changes:#x}",
                TestDaclFlags::read(current),
                TestDaclFlags::read(&actual),
            );
        };
        if expected_control != actual.dacl_control()? {
            #[cfg(test)]
            report_readback("mismatch");
            return Err(unsupported(
                "the staged file did not retain the Windows DACL protection and inheritance flags",
            ));
        }
        #[cfg(test)]
        if TRACE_DACL_READBACK.get() {
            report_readback("match");
        }
        Ok(())
    }

    struct Descriptor {
        pointer: NonNull<c_void>,
        derived: bool,
    }

    impl Descriptor {
        fn from_sddl(sddl: &str) -> io::Result<Self> {
            let text: Vec<_> = sddl.encode_utf16().chain([0]).collect();
            let mut descriptor = ptr::null_mut();
            // SAFETY: text is NUL-terminated and the API supplies a LocalFree-owned descriptor.
            check(unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    text.as_ptr(),
                    SDDL_REVISION_1,
                    &mut descriptor,
                    ptr::null_mut(),
                )
            })?;
            Self::local(descriptor)
        }

        fn create_directory(&self, path: &Path) -> io::Result<()> {
            let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
            let security = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: self.raw(),
                bInheritHandle: 0,
            };
            // SAFETY: wide is NUL-terminated and security borrows the live descriptor.
            check(unsafe { CreateDirectoryW(wide.as_ptr(), &security) })
        }

        fn get(file: &File, info: u32) -> io::Result<Self> {
            let mut descriptor = ptr::null_mut();
            // SAFETY: the handle is live and the API allocates the returned descriptor.
            check_code(unsafe {
                GetSecurityInfo(
                    file.as_raw_handle(),
                    SE_FILE_OBJECT,
                    info,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    &mut descriptor,
                )
            })?;
            Self::local(descriptor)
        }

        fn local(pointer: PSECURITY_DESCRIPTOR) -> io::Result<Self> {
            Self::new(pointer, false)
        }

        fn derived(pointer: PSECURITY_DESCRIPTOR) -> io::Result<Self> {
            Self::new(pointer, true)
        }

        fn new(pointer: PSECURITY_DESCRIPTOR, derived: bool) -> io::Result<Self> {
            let pointer = NonNull::new(pointer)
                .ok_or_else(|| unsupported("Windows returned no security descriptor"))?;
            Ok(Self { pointer, derived })
        }

        fn raw(&self) -> PSECURITY_DESCRIPTOR {
            self.pointer.as_ptr()
        }

        fn inherit(&self, token: &OwnedHandle, directory: bool) -> io::Result<Self> {
            let mut descriptor = ptr::null_mut();
            // SAFETY: all borrowed handles, descriptors and the generic access map are live.
            check(unsafe {
                CreatePrivateObjectSecurityEx(
                    self.raw(),
                    ptr::null_mut(),
                    &mut descriptor,
                    ptr::null(),
                    i32::from(directory),
                    SEF_DACL_AUTO_INHERIT,
                    token.as_raw_handle(),
                    &FILE_ACCESS_MAPPING,
                )
            })?;
            Self::derived(descriptor)
        }

        fn allows(&self, token: &OwnedHandle, access: u32) -> io::Result<bool> {
            let mut privileges = PRIVILEGE_SET::default();
            let mut privilege_length = size_of::<PRIVILEGE_SET>() as u32;
            let mut granted = 0;
            let mut status = 0;
            // SAFETY: the descriptor, impersonation token, generic map and outputs are live.
            // The requested rights do not require privileges.
            check(unsafe {
                AccessCheck(
                    self.raw(),
                    token.as_raw_handle(),
                    access,
                    &FILE_ACCESS_MAPPING,
                    &mut privileges,
                    &mut privilege_length,
                    &mut granted,
                    &mut status,
                )
            })?;
            Ok(status != 0)
        }

        fn owner(&self) -> io::Result<PSID> {
            let mut sid = ptr::null_mut();
            let mut defaulted = 0;
            // SAFETY: Windows borrows self and points sid to the descriptor's owner.
            check(unsafe { GetSecurityDescriptorOwner(self.raw(), &mut sid, &mut defaulted) })?;
            Ok(sid)
        }

        fn group(&self) -> io::Result<PSID> {
            let mut sid = ptr::null_mut();
            let mut defaulted = 0;
            // SAFETY: Windows borrows self and points sid to the descriptor's group.
            check(unsafe { GetSecurityDescriptorGroup(self.raw(), &mut sid, &mut defaulted) })?;
            Ok(sid)
        }

        fn dacl(&self) -> io::Result<Acl<'_>> {
            let mut acl = ptr::null_mut();
            let mut present = 0;
            let mut defaulted = 0;
            // SAFETY: Windows borrows self and points acl to the descriptor's discretionary ACL.
            check(unsafe {
                GetSecurityDescriptorDacl(self.raw(), &mut present, &mut acl, &mut defaulted)
            })?;
            if present == 0 {
                return Err(unsupported(
                    "the Windows security descriptor has no discretionary ACL",
                ));
            }
            Ok(Acl(acl, self))
        }

        fn dacl_control(&self) -> io::Result<u16> {
            let mut control = 0;
            let mut revision = 0;
            // SAFETY: the descriptor is live and both outputs are writable.
            check(unsafe {
                GetSecurityDescriptorControl(self.raw(), &mut control, &mut revision)
            })?;
            Ok(control & (SE_DACL_PROTECTED | SE_DACL_AUTO_INHERITED))
        }

        fn policy(&self) -> io::Result<Option<&[u8]>> {
            let mut acl = ptr::null_mut();
            let mut present = 0;
            let mut defaulted = 0;
            // SAFETY: This reads only the access-control SACL entries requested by Descriptor::get.
            check(unsafe {
                GetSecurityDescriptorSacl(self.raw(), &mut present, &mut acl, &mut defaulted)
            })?;
            if present == 0 {
                return Ok(None);
            }
            Ok(Acl(acl, self)
                .entries()?
                .filter(|entries| !entries.is_empty()))
        }

        fn has_limited_inheritance(&self) -> io::Result<bool> {
            let acl = self.dacl()?;
            let Some(info) = acl.info()? else {
                return Ok(false);
            };
            for index in 0..info.AceCount {
                let mut ace = ptr::null_mut();
                // SAFETY: index is within the descriptor-owned DACL's validated ACE count.
                // On success, GetAce returns a live ACE starting with an ACE_HEADER.
                let flags = unsafe {
                    check(GetAce(acl.0, index, &mut ace))?;
                    (*ace.cast::<ACE_HEADER>()).AceFlags
                };
                if u32::from(flags) & NO_PROPAGATE_INHERIT_ACE != 0 {
                    return Ok(true);
                }
            }
            Ok(false)
        }
    }

    impl Drop for Descriptor {
        fn drop(&mut self) {
            // SAFETY: each pointer is owned here and released through its matching allocator.
            unsafe {
                if self.derived {
                    let mut descriptor = self.raw();
                    // The API writes back through the slot despite the binding's const pointer.
                    DestroyPrivateObjectSecurity(ptr::from_mut(&mut descriptor));
                } else {
                    LocalFree(self.raw());
                }
            }
        }
    }

    struct Acl<'a>(*const ACL, &'a Descriptor);

    impl<'a> Acl<'a> {
        fn info(&self) -> io::Result<Option<ACL_SIZE_INFORMATION>> {
            if self.0.is_null() {
                return Ok(None);
            }
            let mut info = ACL_SIZE_INFORMATION::default();
            // SAFETY: the descriptor owns the ACL and the fixed-size output is writable.
            check(unsafe {
                GetAclInformation(
                    self.0,
                    ptr::from_mut(&mut info).cast(),
                    size_of::<ACL_SIZE_INFORMATION>() as u32,
                    AclSizeInformation,
                )
            })?;
            Ok(Some(info))
        }

        fn entries(&self) -> io::Result<Option<&'a [u8]>> {
            let Some(info) = self.info()? else {
                return Ok(None);
            };
            let _descriptor = self.1;
            // Skip the ACL header, whose capacity and padding are not part of the access policy.
            let header_size = size_of::<ACL>();
            let length = (info.AclBytesInUse as usize)
                .checked_sub(header_size)
                .ok_or_else(|| unsupported("Windows returned an incomplete ACL"))?;
            // SAFETY: Windows reported the used byte extent of this descriptor-owned ACL. The
            // checked offset and length cover only the ACEs inside that extent.
            Ok(Some(unsafe {
                slice::from_raw_parts(self.0.cast::<u8>().add(header_size), length)
            }))
        }
    }

    fn effective_token() -> io::Result<OwnedHandle> {
        let mut token: HANDLE = ptr::null_mut();
        let access = TOKEN_QUERY | TOKEN_DUPLICATE;
        // SAFETY: the thread pseudo-handle is valid and token is writable.
        if unsafe { OpenThreadToken(GetCurrentThread(), access, 1, &mut token) } == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_NO_TOKEN as i32) {
                return Err(error);
            }
            // SAFETY: the process pseudo-handle is valid and token is writable.
            check(unsafe { OpenProcessToken(GetCurrentProcess(), access, &mut token) })?;
        }
        // SAFETY: either successful open returned an owned, non-pseudo token handle.
        Ok(unsafe { OwnedHandle::from_raw_handle(token) })
    }

    fn impersonation_token(token: &OwnedHandle) -> io::Result<OwnedHandle> {
        let mut client = ptr::null_mut();
        // SAFETY: the effective token grants duplication and the output handle is writable.
        check(unsafe {
            DuplicateToken(token.as_raw_handle(), SecurityIdentification, &mut client)
        })?;
        // SAFETY: a successful call returned an owned impersonation token for AccessCheck.
        Ok(unsafe { OwnedHandle::from_raw_handle(client) })
    }

    fn open_staged(path: &Path) -> io::Result<File> {
        OpenOptions::new()
            .access_mode(
                FILE_READ_ATTRIBUTES
                    | FILE_WRITE_ATTRIBUTES
                    | READ_CONTROL
                    | WRITE_DAC
                    | WRITE_OWNER,
            )
            .open(path)
    }

    fn directory_or_file(path: &Path, access: u32) -> io::Result<File> {
        OpenOptions::new()
            .access_mode(access)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
    }

    fn same_sid(first: PSID, second: PSID) -> bool {
        if first.is_null() || second.is_null() {
            return first == second;
        }
        // SAFETY: both pointers are valid SIDs within live security descriptors.
        unsafe { EqualSid(first, second) != 0 }
    }

    fn check(result: i32) -> io::Result<()> {
        if result != 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    fn check_code(result: u32) -> io::Result<()> {
        if result == 0 {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(result as i32))
        }
    }

    fn check_nt_status(status: NTSTATUS) -> io::Result<()> {
        if status == STATUS_SUCCESS {
            return Ok(());
        }
        // SAFETY: the converter accepts any NTSTATUS value and has no pointer arguments.
        let error = unsafe { RtlNtStatusToDosError(status) };
        Err(io::Error::from_raw_os_error(error as i32))
    }

    #[cfg(test)]
    pub(super) fn create_test_directory(path: &Path, sddl: &str) -> io::Result<()> {
        Descriptor::from_sddl(sddl)?.create_directory(path)
    }

    #[cfg(test)]
    pub(super) fn set_test_dacl(path: &Path, sddl: &str) -> io::Result<()> {
        let file = directory_or_file(path, WRITE_DAC)?;
        let descriptor = Descriptor::from_sddl(sddl)?;
        // SAFETY: the file or directory handle and the source descriptor remain live.
        check_nt_status(unsafe {
            NtSetSecurityObject(
                file.as_raw_handle(),
                DACL_SECURITY_INFORMATION,
                descriptor.raw(),
            )
        })
    }

    #[cfg(test)]
    thread_local! {
        // Only the direct-sibling fixture needs the successful setter's evidence.
        pub(super) static TRACE_DACL_READBACK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    #[cfg(test)]
    #[derive(PartialEq)]
    struct TestDaclFlags(u16);

    #[cfg(test)]
    impl TestDaclFlags {
        fn read(descriptor: &Descriptor) -> io::Result<Self> {
            let mut control = 0;
            let mut revision = 0;
            // SAFETY: the borrowed descriptor is live and both outputs are writable.
            check(unsafe {
                GetSecurityDescriptorControl(descriptor.raw(), &mut control, &mut revision)
            })?;
            Ok(Self(
                control & (SE_DACL_PROTECTED | SE_DACL_AUTO_INHERITED | SE_DACL_AUTO_INHERIT_REQ),
            ))
        }
    }

    #[cfg(test)]
    impl std::fmt::Debug for TestDaclFlags {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(
                formatter,
                "{:#06x}(P={},AI={},AR={})",
                self.0,
                self.0 & SE_DACL_PROTECTED != 0,
                self.0 & SE_DACL_AUTO_INHERITED != 0,
                self.0 & SE_DACL_AUTO_INHERIT_REQ != 0,
            )
        }
    }

    #[cfg(test)]
    mod dacl_trace {
        use super::*;
        use windows_sys::Win32::Security::GetKernelObjectSecurity;

        pub(super) fn log(message: std::fmt::Arguments<'_>) {
            use std::io::Write;
            let _ = writeln!(io::stderr().lock(), "{message}");
        }

        // Use the same LocalFree ownership as Descriptor::get without enabling another crate feature.
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn LocalAlloc(flags: u32, bytes: usize) -> *mut c_void;
        }

        fn kernel(file: &File) -> io::Result<Descriptor> {
            let handle = file.as_raw_handle();
            let mut needed = 0;
            // SAFETY: a zero-length query takes no buffer and writes the required byte count.
            unsafe {
                GetKernelObjectSecurity(
                    handle,
                    DISCRETIONARY_SECURITY,
                    ptr::null_mut(),
                    0,
                    &mut needed,
                )
            };
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32) {
                return Err(error);
            }
            // SAFETY: LMEM_FIXED returns a pointer, owned by the descriptor even on query failure.
            let allocation = unsafe { LocalAlloc(0, needed as usize) };
            if allocation.is_null() {
                return Err(io::Error::last_os_error());
            }
            let buffer = Descriptor::local(allocation)?;
            // SAFETY: the live allocation covers the requested self-relative descriptor.
            check(unsafe {
                GetKernelObjectSecurity(
                    handle,
                    DISCRETIONARY_SECURITY,
                    buffer.raw(),
                    needed,
                    &mut needed,
                )
            })?;
            Ok(buffer)
        }

        // CreateHardLinkW adds a name, not a new security descriptor. Keep both handles
        // live and reverse the read order to distinguish a stable difference from drift.
        #[test]
        fn hard_link_dacl_views_by_parent() -> Result<(), (io::ErrorKind, Option<i32>)> {
            // TempDir setup and cleanup errors may include the user's directory name.
            compare_hard_link_views().map_err(|error| (error.kind(), error.raw_os_error()))
        }

        fn compare_hard_link_views() -> io::Result<()> {
            use windows_sys::Win32::Storage::FileSystem::{
                BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
            };

            fn identity(file: &File, links: u32) -> io::Result<(u32, u32, u32)> {
                let mut info = BY_HANDLE_FILE_INFORMATION::default();
                // SAFETY: the handle is live and info is writable.
                check(unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) })?;
                assert!(info.nNumberOfLinks == links, "unexpected hard-link count");
                Ok((
                    info.dwVolumeSerialNumber,
                    info.nFileIndexHigh,
                    info.nFileIndexLow,
                ))
            }

            fn snapshot(file: &File) -> io::Result<[Descriptor; 3]> {
                Ok([
                    Descriptor::get(file, DISCRETIONARY_SECURITY)?,
                    Descriptor::get(file, DISCRETIONARY_SECURITY | ACCESS_POLICY)?,
                    kernel(file)?,
                ])
            }

            fn changed(label: &str, a: &Descriptor, b: &Descriptor) -> io::Result<bool> {
                let left = TestDaclFlags::read(a)?;
                let right = TestDaclFlags::read(b)?;
                let owner = same_sid(a.owner()?, b.owner()?);
                let group = same_sid(a.group()?, b.group()?);
                let entries = a.dacl()?.entries()? == b.dacl()?.entries()?;
                if left == right && owner && group && entries {
                    return Ok(false);
                }
                log(format_args!(
                    "hard-link {label}: {left:?} -> {right:?} owner_equal={owner} group_equal={group}"
                ));
                if !entries {
                    compare(label, a, b)?;
                }
                Ok(true)
            }

            let temp = tempfile::tempdir()?;
            let root = directory_or_file(temp.path(), FILE_READ_ATTRIBUTES)?;
            let mut fs_name = [0_u16; 32];
            // SAFETY: root is live, the name buffer is writable, all other outputs are omitted.
            check(unsafe {
                GetVolumeInformationByHandleW(
                    root.as_raw_handle(),
                    ptr::null_mut(),
                    0,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    fs_name.as_mut_ptr(),
                    fs_name.len() as u32,
                )
            })?;
            if String::from_utf16_lossy(&fs_name).trim_end_matches('\0') != "NTFS" {
                return Err(unsupported("hard-link diagnostic requires NTFS"));
            }

            drop(root);
            let first = temp.path().join("first");
            let second = temp.path().join("second");
            create_test_directory(&first, "D:P(A;OICI;FA;;;OW)(A;OICI;FR;;;WD)")?;
            create_test_directory(&second, "D:P(A;OICI;FA;;;OW)")?;
            let source = first.join("leaf");
            let alias = second.join("leaf");
            fs::write(&source, b"fixture")?;
            let seed = File::open(&source)?;
            let id = identity(&seed, 1)?;
            let before = snapshot(&seed)?;
            fs::hard_link(&source, &alias)?;
            assert!(identity(&seed, 2)? == id, "seed identity changed");
            let after = snapshot(&seed)?;

            // Both comparison handles see the same link topology from open onwards.
            let a = File::open(&source)?;
            let b = File::open(&alias)?;
            assert!(
                identity(&a, 2)? == id && identity(&b, 2)? == id,
                "different file identity"
            );
            let (a1, b1) = (snapshot(&a)?, snapshot(&b)?);
            let (b2, a2) = (snapshot(&b)?, snapshot(&a)?);

            // Compare policy only between views that requested it.
            let policy = before[1].policy()?;
            let mut drift = false;
            for view in [&after, &a1, &b1, &b2, &a2] {
                drift |= view[1].policy()? != policy;
            }
            if drift {
                log(format_args!("hard-link D+policy: access policy differs"));
            }
            let mut varies = false;
            for (i, name) in ["D", "D+policy", "kernel-D"].iter().enumerate() {
                drift |= changed(&format!("{name} seed before/after"), &before[i], &after[i])?;
                drift |= changed(&format!("{name} seed/reopened A"), &after[i], &a1[i])?;
                drift |= changed(&format!("{name} A/repeat"), &a1[i], &a2[i])?;
                drift |= changed(&format!("{name} B/repeat"), &b1[i], &b2[i])?;
                varies |= changed(&format!("{name} A/B"), &a1[i], &b1[i])?;
            }
            for (name, views) in [("A", &a1), ("B", &b1)] {
                changed(&format!("{name} D/D+policy"), &views[0], &views[1])?;
                changed(&format!("{name} D/kernel-D"), &views[0], &views[2])?;
                changed(&format!("{name} D+policy/kernel-D"), &views[1], &views[2])?;
            }
            let result = match (drift, varies) {
                (true, _) => "inconclusive: same-name drift or policy discrepancy",
                (false, true) => "stable difference between names",
                (false, false) => "inconclusive: no name difference observed",
            };
            drop((seed, a, b));
            temp.close()?;
            log(format_args!("hard-link NTFS identity confirmed: {result}"));
            Ok(())
        }

        // Each comparison uses the caller's existing handle. Diagnostic errors never select a view.
        pub(super) fn views(
            point: &str,
            file: &File,
            base: &Descriptor,
            other_mask: u32,
            submitted: Option<&Descriptor>,
        ) -> Option<Descriptor> {
            let (base_name, other) = if other_mask == DISCRETIONARY_SECURITY {
                ("D+policy", "D")
            } else {
                ("D", "D+policy")
            };
            log(format_args!(
                "DACL {point} {base_name}={:?}",
                TestDaclFlags::read(base)
            ));
            let compare_view = |name: &str, result: io::Result<Descriptor>| match result {
                Ok(view) => {
                    log(format_args!(
                        "DACL {point} {name}={:?}",
                        TestDaclFlags::read(&view)
                    ));
                    difference(&format!("{point} {base_name} vs {name}"), base, &view);
                    if let Some(expected) = submitted {
                        difference(&format!("submitted vs {point} {name}"), expected, &view);
                    }
                    Some(view)
                }
                Err(error) => {
                    log(format_args!("DACL {point} {name} query failed: {error}"));
                    None
                }
            };
            let alternate = compare_view(other, Descriptor::get(file, other_mask));
            let _ = compare_view("kernel-D", kernel(file));
            alternate
        }

        pub(super) fn difference(label: &str, left: &Descriptor, right: &Descriptor) {
            if let Err(error) = compare(label, left, right) {
                log(format_args!("DACL {label} comparison failed: {error}"));
            }
        }

        fn compare(label: &str, left: &Descriptor, right: &Descriptor) -> io::Result<()> {
            let a = left.dacl()?;
            let b = right.dacl()?;
            if a.entries()? == b.entries()? {
                log(format_args!("DACL {label} entries equal"));
                return Ok(());
            }
            let counts = [a.info()?.map(|v| v.AceCount), b.info()?.map(|v| v.AceCount)];
            log(format_args!(
                "DACL {label} entries differ: counts={counts:?}"
            ));
            for i in 0..counts.into_iter().flatten().max().unwrap_or_default() {
                let x = ace(&a, counts[0], i)?;
                let y = ace(&b, counts[1], i)?;
                if x != y {
                    let shape = |ace: &[u8]| (ace[0], ace[1], ace.len());
                    log(format_args!(
                        "DACL {label} first={i} (type,flags,size)={:?}/{:?}",
                        x.map(shape),
                        y.map(shape)
                    ));
                    if x.is_some() {
                        for j in i + 1..counts[1].unwrap_or_default() {
                            if ace(&b, counts[1], j)? == x {
                                log(format_args!(
                                    "DACL {label} same left ACE at right index {j}"
                                ));
                                break;
                            }
                        }
                    }
                    // Decode only ordinary allow/deny ACEs: header, access mask, SID.
                    if let (Some(x), Some(y)) = (x, y)
                        && matches!(x[0], 0 | 1)
                        && matches!(y[0], 0 | 1)
                        && x.len() >= 8
                        && y.len() >= 8
                    {
                        log(format_args!(
                            "DACL {label} mask_equal={} sid_equal={}",
                            x[4..8] == y[4..8],
                            x[8..] == y[8..]
                        ));
                    }
                    break;
                }
            }
            Ok(())
        }

        fn ace<'a>(acl: &Acl<'a>, count: Option<u32>, index: u32) -> io::Result<Option<&'a [u8]>> {
            if index >= count.unwrap_or_default() {
                return Ok(None);
            }
            let mut entry = ptr::null_mut();
            // SAFETY: the count came from this live ACL. GetAce returns a descriptor-owned ACE
            // whose header size includes the header itself. No SID bytes are printed.
            unsafe {
                check(GetAce(acl.0, index, &mut entry))?;
                let len = (*entry.cast::<ACE_HEADER>()).AceSize as usize;
                Ok(Some(slice::from_raw_parts(entry.cast(), len)))
            }
        }
    }

    // Compare all SDDL fields, but never print the account identifiers in assertion failures.
    #[cfg(test)]
    #[derive(PartialEq)]
    pub(super) struct TestSddl {
        text: String,
        flags: TestDaclFlags,
    }

    #[cfg(test)]
    impl TestSddl {
        pub(super) fn contains(&self, fragment: &str) -> bool {
            self.text.contains(fragment)
        }
    }

    #[cfg(test)]
    impl std::fmt::Debug for TestSddl {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            self.flags.fmt(formatter)
        }
    }

    #[cfg(test)]
    pub(super) struct TestDacl(Descriptor);

    #[cfg(test)]
    impl TestDacl {
        pub(super) fn compare_staged(&self, staged: &Self) {
            dacl_trace::difference("direct D vs staged D", &self.0, &staged.0);
        }
    }

    #[cfg(test)]
    #[track_caller]
    pub(super) fn test_discretionary_sddl(path: &Path) -> io::Result<TestSddl> {
        test_discretionary_snapshot(path).map(|(sddl, _)| sddl)
    }

    #[cfg(test)]
    #[track_caller]
    pub(super) fn test_discretionary_snapshot(path: &Path) -> io::Result<(TestSddl, TestDacl)> {
        use windows_sys::Win32::Security::Authorization::ConvertSecurityDescriptorToStringSecurityDescriptorW;

        let file = directory_or_file(path, READ_CONTROL)?;
        let descriptor = Descriptor::get(&file, DISCRETIONARY_SECURITY)?;
        let _ = dacl_trace::views(
            &format!("fixture:{}", std::panic::Location::caller().line()),
            &file,
            &descriptor,
            DISCRETIONARY_SECURITY | ACCESS_POLICY,
            None,
        );
        let mut text = ptr::null_mut();
        let mut length = 0;
        // SAFETY: the API borrows the live descriptor and writes the allocated text and its length.
        check(unsafe {
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor.raw(),
                SDDL_REVISION_1,
                DISCRETIONARY_SECURITY,
                &mut text,
                &mut length,
            )
        })?;
        // SAFETY: success returns this many UTF-16 units in a LocalFree-owned allocation.
        let result = unsafe {
            let units = slice::from_raw_parts(text, length as usize);
            let result = String::from_utf16_lossy(units.strip_suffix(&[0]).unwrap_or(units));
            LocalFree(text.cast());
            result
        };
        let sddl = TestSddl {
            text: result,
            flags: TestDaclFlags::read(&descriptor)?,
        };
        Ok((sddl, TestDacl(descriptor)))
    }

    #[cfg(test)]
    pub(super) fn set_test_extended_attribute(file: &File) -> io::Result<()> {
        #[repr(align(4))]
        struct EaEntry([u8; 16]);

        // One FILE_FULL_EA_INFORMATION record: no next entry, name "EA1", value "moth".
        let entry = EaEntry(*b"\0\0\0\0\0\x03\x04\0EA1\0moth");
        let mut status = IoStatusBlock::default();
        // SAFETY: the test opens a synchronous writable handle and the aligned record and
        // writable status block remain live until the native call completes.
        check_nt_status(unsafe {
            NtSetEaFile(
                file.as_raw_handle(),
                &mut status,
                entry.0.as_ptr().cast(),
                entry.0.len() as u32,
            )
        })
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod host {
    use super::{Path, PathBuf, io, unsupported};

    pub(super) fn volume(_: &Path) -> io::Result<u64> {
        Err(unsupported(
            "recoverable publication is unsupported on this host",
        ))
    }

    pub(super) fn create_private_directory(_: &Path) -> io::Result<PathBuf> {
        Err(unsupported(
            "recoverable publication is unsupported on this host",
        ))
    }

    pub(super) fn prepare_replacement(_: &Path, _: &Path) -> io::Result<()> {
        Err(unsupported(
            "recoverable publication is unsupported on this host",
        ))
    }

    pub(super) fn prepare_new_file(_: &Path, _: &Path) -> io::Result<()> {
        Err(unsupported(
            "recoverable publication is unsupported on this host",
        ))
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos", windows)))]
#[path = "tests/platform_tests.rs"]
mod platform_tests;
