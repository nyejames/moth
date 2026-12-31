//! Native staging and replacement checks against disposable filesystem entries.

use super::{
    check_volume, create_private_directory, prepare_new_file, prepare_replacement, volume,
};
use std::fs;
use std::io;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::{fs::File, io::Write};

#[test]
fn read_only_output_is_not_replaced_or_truncated() {
    let temporary = tempfile::tempdir().unwrap();
    let original = temporary.path().join("original");
    let staged = temporary.path().join("staged");
    fs::write(&original, b"old contents").unwrap();
    fs::write(&staged, b"new contents").unwrap();
    let original_permissions = fs::metadata(&original).unwrap().permissions();
    let mut read_only = original_permissions.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&original, read_only).unwrap();

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let staged_file = File::open(&staged).unwrap();
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let result = prepare_replacement(&original, &staged_file);
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let result = prepare_replacement(&original, &staged);
    fs::set_permissions(&original, original_permissions).unwrap();

    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(fs::read(&original).unwrap(), b"old contents");
    assert_eq!(fs::read(&staged).unwrap(), b"new contents");
}

#[test]
fn existing_file_and_directory_share_the_staging_volume() {
    let temporary = tempfile::tempdir().unwrap();
    let staging = create_private_directory(temporary.path()).unwrap();
    let original = temporary.path().join("original");
    fs::write(&original, b"contents").unwrap();

    let staging_volume = volume(&staging).unwrap();
    check_volume(&staging_volume, temporary.path()).unwrap();
    check_volume(&staging_volume, &original).unwrap();
    let missing = temporary.path().join("missing");
    assert_eq!(
        check_volume(&staging_volume, &missing).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&staging).unwrap().permissions().mode() & 0o077,
            0
        );
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn replacement_retains_unix_permissions_and_ownership_on_install() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let temporary = tempfile::tempdir().unwrap();
    let staging = create_private_directory(temporary.path()).unwrap();
    let original = temporary.path().join("original");
    let staged = staging.join("replacement");
    fs::write(&original, b"old content").unwrap();
    fs::write(&staged, b"new content").unwrap();
    #[cfg(target_os = "linux")]
    let overlay = rustix::fs::statfs(&original).unwrap().f_type
        == libc::OVERLAYFS_SUPER_MAGIC as rustix::fs::FsWord;
    #[cfg(target_os = "macos")]
    let overlay = false;
    fs::set_permissions(&original, fs::Permissions::from_mode(0o751)).unwrap();
    if overlay {
        assert_eq!(
            prepare_replacement(&original, &File::open(&staged).unwrap())
                .unwrap_err()
                .kind(),
            io::ErrorKind::Unsupported
        );
        assert_eq!(fs::read(&original).unwrap(), b"old content");
        fs::set_permissions(&original, fs::Permissions::from_mode(0o640)).unwrap();
    }
    let old_metadata = fs::metadata(&original).unwrap();
    #[cfg(target_os = "macos")]
    {
        use rustix::fs::{XattrFlags, setxattr};
        setxattr(
            &original,
            c"org.moth.test",
            b"preserve",
            XattrFlags::empty(),
        )
        .unwrap();
        setxattr(&staged, c"org.moth.stage", b"discard", XattrFlags::empty()).unwrap();
    }

    prepare_replacement(&original, &File::open(&staged).unwrap()).unwrap();
    assert_eq!(fs::read(&original).unwrap(), b"old content");
    let backup = staging.join("backup");
    fs::rename(&original, &backup).unwrap();
    fs::rename(&staged, &original).unwrap();

    let installed = fs::metadata(&original).unwrap();
    assert_eq!(
        installed.permissions().mode() & 0o777,
        old_metadata.mode() & 0o777
    );
    assert_eq!(
        (installed.uid(), installed.gid()),
        (old_metadata.uid(), old_metadata.gid())
    );
    assert_eq!(fs::read(&original).unwrap(), b"new content");
    assert_eq!(fs::read(&backup).unwrap(), b"old content");
    #[cfg(target_os = "macos")]
    {
        let mut value = [0; 16];
        let length = rustix::fs::getxattr(&original, c"org.moth.test", &mut value[..]).unwrap();
        assert_eq!(&value[..length], b"preserve");
        assert_eq!(
            rustix::fs::getxattr_query(&original, c"org.moth.stage").unwrap_err(),
            rustix::io::Errno::NOATTR
        );
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn unix_publication_accepts_a_write_only_staged_file() {
    use std::env;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    const CHILD_MARKER: &str = "MOTH_PUBLICATION_WRITE_ONLY_TEST";
    // SAFETY: geteuid reads the effective user ID without changing process state.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("testing write-only modes requires an unprivileged test runner");
        return;
    }
    if env::var_os(CHILD_MARKER).is_none() {
        let (_, module) = module_path!().split_once("::").unwrap();
        let output = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                &format!("{module}::unix_publication_accepts_a_write_only_staged_file"),
            ])
            .env(CHILD_MARKER, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        return;
    }

    let temporary = tempfile::tempdir().unwrap();
    let original = temporary.path().join("original");
    fs::write(&original, b"old").unwrap();
    fs::set_permissions(&original, fs::Permissions::from_mode(0o640)).unwrap();
    // SAFETY: only this subprocess changes its umask, before creating any test staging.
    let previous = unsafe { libc::umask(0o444) };
    let staging = create_private_directory(temporary.path()).unwrap();
    let replacement_path = staging.join("replacement");
    let new_path = staging.join("new");
    let mut replacement = File::create_new(&replacement_path).unwrap();
    let mut new_file = File::create_new(&new_path).unwrap();
    // SAFETY: restore the child process's original mask.
    unsafe { libc::umask(previous) };
    replacement.write_all(b"replacement").unwrap();
    new_file.write_all(b"new").unwrap();
    assert_eq!(
        File::open(&replacement_path).unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );

    prepare_replacement(&original, &replacement).unwrap();
    prepare_new_file(temporary.path(), &new_file, &staging).unwrap();
    drop((replacement, new_file));
    let new_destination = temporary.path().join("new");
    fs::rename(&replacement_path, &original).unwrap();
    fs::rename(&new_path, &new_destination).unwrap();

    assert_eq!(fs::read(&original).unwrap(), b"replacement");
    let metadata = fs::metadata(new_destination).unwrap();
    assert_eq!(metadata.permissions().mode() & 0o777, 0o222);
}

#[cfg(target_os = "linux")]
#[test]
fn linux_rejects_a_different_mount() {
    use std::path::Path;

    let temporary = tempfile::tempdir().unwrap();
    let staging_volume = volume(temporary.path()).unwrap();
    let error = check_volume(&staging_volume, Path::new("/proc")).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::CrossesDevices);
}

#[cfg(target_os = "linux")]
#[test]
fn linux_rejects_a_same_device_bind_mount() {
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;

    // Container CI commonly exposes a same-device proc bind mount.
    let proc = Path::new("/proc");
    let sys = proc.join("sys");
    if fs::metadata(proc).unwrap().dev() != fs::metadata(&sys).unwrap().dev()
        || super::linux::mount_stat(proc).unwrap().stx_mnt_id
            == super::linux::mount_stat(&sys).unwrap().stx_mnt_id
    {
        eprintln!("same-device proc bind mount is not available");
        return;
    }
    let error = check_volume(&volume(proc).unwrap(), &sys).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::CrossesDevices);
}

#[cfg(target_os = "linux")]
#[test]
fn linux_rejects_a_same_mount_btrfs_subvolume() {
    use std::env;
    use std::os::unix::fs::MetadataExt;
    use std::path::PathBuf;

    // Use an existing mounted fixture. The variable names the nested subvolume root,
    // not a mountpoint. No mounts or subvolumes are created or changed by this test.
    let Some(subvolume) = env::var_os("MOTH_TEST_BTRFS_SUBVOLUME") else {
        eprintln!("MOTH_TEST_BTRFS_SUBVOLUME is not configured");
        return;
    };
    let subvolume = fs::canonicalize(PathBuf::from(subvolume)).unwrap();
    let parent = subvolume.parent().unwrap();
    assert_eq!(
        rustix::fs::statfs(&subvolume).unwrap().f_type,
        libc::BTRFS_SUPER_MAGIC as rustix::fs::FsWord
    );
    assert_eq!(
        super::linux::mount_stat(parent).unwrap().stx_mnt_id,
        super::linux::mount_stat(&subvolume).unwrap().stx_mnt_id
    );
    assert_ne!(
        fs::metadata(parent).unwrap().dev(),
        fs::metadata(&subvolume).unwrap().dev()
    );
    let temporary = tempfile::tempdir_in(&subvolume).unwrap();
    let child = temporary.path().join("output");
    fs::write(&child, b"output").unwrap();
    let staging_volume = volume(parent).unwrap();
    for endpoint in [&subvolume, &child] {
        let error = check_volume(&staging_volume, endpoint).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::CrossesDevices);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn linux_publishes_new_and_replacement_files_on_tmpfs() {
    use rustix::fs::{FsWord, statfs};
    use std::path::Path;

    let shared = Path::new("/dev/shm");
    if !statfs(shared).is_ok_and(|stat| stat.f_type == libc::TMPFS_MAGIC as FsWord) {
        eprintln!("tmpfs is not available at /dev/shm");
        return;
    }
    let temporary = tempfile::tempdir_in(shared).unwrap();
    let staging = create_private_directory(temporary.path()).unwrap();
    let destination = temporary.path().join("output");
    let slot = staging.join("slot");

    let mut staged = File::create_new(&slot).unwrap();
    staged.write_all(b"first").unwrap();
    prepare_new_file(temporary.path(), &staged, &staging).unwrap();
    drop(staged);
    fs::rename(&slot, &destination).unwrap();
    assert_eq!(fs::read(&destination).unwrap(), b"first");

    let mut staged = File::create_new(&slot).unwrap();
    staged.write_all(b"second").unwrap();
    prepare_replacement(&destination, &staged).unwrap();
    drop(staged);
    fs::rename(&slot, &destination).unwrap();
    assert_eq!(fs::read(&destination).unwrap(), b"second");
}

#[cfg(target_os = "linux")]
#[test]
fn linux_refuses_to_drop_an_inherited_inode_flag() {
    use rustix::fs::{IFlags, ioctl_getflags, ioctl_setflags};
    use rustix::io::Errno;

    let temporary = tempfile::tempdir().unwrap();
    let destination = temporary.path().join("destination");
    fs::create_dir(&destination).unwrap();
    let parent = File::open(&destination).unwrap();
    let flags = match ioctl_getflags(&parent) {
        Ok(flags) => flags,
        Err(Errno::NOTTY | Errno::OPNOTSUPP) => {
            eprintln!("the test filesystem does not expose inode flags");
            return;
        }
        Err(error) => panic!("reading directory inode flags: {error}"),
    };
    ioctl_setflags(&parent, flags | IFlags::NODUMP).unwrap();
    let direct_path = destination.join("direct");
    let direct = File::create_new(&direct_path).unwrap();
    if !ioctl_getflags(&direct).unwrap().contains(IFlags::NODUMP) {
        eprintln!("the test filesystem does not inherit NODUMP");
        return;
    }

    let staging = create_private_directory(temporary.path()).unwrap();
    let staging_file = File::open(&staging).unwrap();
    let flags = ioctl_getflags(&staging_file).unwrap();
    if flags.contains(IFlags::NODUMP) {
        ioctl_setflags(&staging_file, flags - IFlags::NODUMP).unwrap();
    }
    let wrong_policy = File::create_new(staging.join("slot")).unwrap();
    let error = prepare_new_file(&destination, &wrong_policy, &staging).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert!(error.to_string().contains("directory inode policy"));

    let staging = create_private_directory(&destination).unwrap();
    let slot = staging.join("slot");
    let mut staged = File::create_new(&slot).unwrap();
    staged.write_all(b"new").unwrap();
    prepare_new_file(&destination, &staged, &staging).unwrap();
    drop(staged);
    let target = destination.join("installed");
    fs::rename(slot, &target).unwrap();
    let installed = File::open(&target).unwrap();
    assert_eq!(fs::read(target).unwrap(), b"new");
    assert!(ioctl_getflags(installed).unwrap().contains(IFlags::NODUMP));
}

#[cfg(target_os = "linux")]
#[test]
fn replacement_retains_posix_acl_and_user_metadata() {
    use rustix::fs::{XattrFlags, getxattr, setxattr};
    use std::os::unix::fs::MetadataExt;

    let temporary = tempfile::tempdir().unwrap();
    let original = temporary.path().join("original");
    let staged = temporary.path().join("staged");
    fs::write(&original, b"old content").unwrap();
    fs::write(&staged, b"new content").unwrap();
    // Linux's POSIX ACL xattr encodes a header, then tag, permission and ID for each entry.
    let other_user = if fs::metadata(&original).unwrap().uid() == 65534 {
        65533_u32
    } else {
        65534
    };
    let mut acl = 2_u32.to_le_bytes().to_vec();
    for (tag, permission, id) in [
        (0x01_u16, 0x06_u16, u32::MAX),
        (0x02, 0x04, other_user),
        (0x04, 0x00, u32::MAX),
        (0x10, 0x04, u32::MAX),
        (0x20, 0x00, u32::MAX),
    ] {
        acl.extend(tag.to_le_bytes());
        acl.extend(permission.to_le_bytes());
        acl.extend(id.to_le_bytes());
    }
    setxattr(
        &original,
        c"system.posix_acl_access",
        &acl,
        XattrFlags::empty(),
    )
    .unwrap();
    setxattr(
        &original,
        c"user.moth-test",
        b"preserve",
        XattrFlags::empty(),
    )
    .unwrap();
    setxattr(&staged, c"user.stage-only", b"discard", XattrFlags::empty()).unwrap();

    prepare_replacement(&original, &File::open(&staged).unwrap()).unwrap();

    let mut value = [0; 64];
    let acl_length = getxattr(&staged, c"system.posix_acl_access", &mut value[..]).unwrap();
    assert_eq!(&value[..acl_length], acl);
    let length = getxattr(&staged, c"user.moth-test", &mut value[..]).unwrap();
    assert_eq!(&value[..length], b"preserve");
    assert_eq!(
        getxattr(&staged, c"user.stage-only", &mut value[..]).unwrap_err(),
        rustix::io::Errno::NODATA
    );
}

#[cfg(target_os = "linux")]
#[test]
fn linux_new_file_group_matches_direct_creation_with_and_without_setgid() {
    use rustix::fs::{FsWord, Gid, fchown, statfs};
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::Path;

    // Use a filesystem with a known creation group rule, without adding or remounting filesystems.
    let directory = std::env::temp_dir();
    let kind = statfs(&directory).unwrap().f_type;
    let temporary = if [
        libc::EXT4_SUPER_MAGIC as FsWord,
        libc::BTRFS_SUPER_MAGIC as FsWord,
        libc::TMPFS_MAGIC as FsWord,
    ]
    .contains(&kind)
    {
        tempfile::tempdir_in(directory).unwrap()
    } else {
        let shared = Path::new("/dev/shm");
        if !statfs(shared).is_ok_and(|stat| stat.f_type == libc::TMPFS_MAGIC as FsWord) {
            eprintln!("no local filesystem with a known group creation rule");
            return;
        }
        tempfile::tempdir_in(shared).unwrap()
    };
    // Changing a directory to one of the caller's supplementary groups needs no privilege.
    let staging = create_private_directory(temporary.path()).unwrap();
    let staging_group = fs::metadata(&staging).unwrap().gid();
    // SAFETY: getgroups with size zero reads only the count; the second call gets that many IDs.
    let count = unsafe { libc::getgroups(0, std::ptr::null_mut()) };
    assert!(count >= 0);
    let mut groups = vec![0; count as usize];
    assert_eq!(
        unsafe { libc::getgroups(count, groups.as_mut_ptr()) },
        count
    );
    let Some(group) = groups.into_iter().find(|&group| group != staging_group) else {
        eprintln!("the test user has no different supplementary group");
        return;
    };
    let destination = temporary.path().join("destination");
    fs::create_dir(&destination).unwrap();
    let parent = File::open(&destination).unwrap();
    fchown(parent, None, Some(Gid::from_raw(group))).unwrap();

    for mode in [0o700, 0o2700] {
        fs::set_permissions(&destination, fs::Permissions::from_mode(mode)).unwrap();
        let direct_path = destination.join("direct");
        fs::write(&direct_path, b"direct").unwrap();
        let expected_group = fs::metadata(&direct_path).unwrap().gid();
        let slot = staging.join("slot");
        let mut staged = File::create_new(&slot).unwrap();
        staged.write_all(b"staged").unwrap();
        prepare_new_file(&destination, &staged, &staging).unwrap();
        drop(staged);
        let installed = destination.join("installed");
        fs::rename(&slot, &installed).unwrap();
        assert_eq!(fs::metadata(&installed).unwrap().gid(), expected_group);
        assert_eq!(fs::read(&installed).unwrap(), b"staged");
        fs::remove_file(direct_path).unwrap();
        fs::remove_file(installed).unwrap();
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn creation_checks_in_a_searchable_but_unlistable_parent() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let staging = create_private_directory(temp.path()).unwrap();
    let parent = temp.path().join("output");
    fs::create_dir(&parent).unwrap();
    let slot = staging.join("slot");
    let staged = File::create_new(&slot).unwrap();
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o300)).unwrap();
    let can_list = fs::read_dir(&parent).is_ok();
    let result = prepare_new_file(&parent, &staged, &staging);
    drop(staged);
    let file = parent.join("installed");
    if result.is_ok() {
        fs::rename(slot, &file).unwrap();
    }
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
    if cfg!(target_os = "linux") && !can_list {
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Unsupported);
        assert!(!file.exists());
    } else {
        result.unwrap();
        assert!(file.is_file());
    }
}

#[cfg(target_os = "macos")]
fn macos_chmod(path: &std::path::Path, arguments: &[&str]) {
    let output = std::process::Command::new("/bin/chmod")
        .args(arguments)
        .arg(path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(target_os = "macos")]
#[test]
fn macos_new_file_ignores_directory_only_acls_but_refuses_file_inheritance() {
    let temporary = tempfile::tempdir().unwrap();
    let staging = create_private_directory(temporary.path()).unwrap();
    for (inheritance, accepted) in [("directory_inherit", true), ("file_inherit", false)] {
        let parent = temporary.path().join(inheritance);
        fs::create_dir(&parent).unwrap();
        macos_chmod(
            &parent,
            &["+a", &format!("everyone allow readattr,{inheritance}")],
        );
        let slot = staging.join(inheritance);
        let mut staged = File::create_new(&slot).unwrap();
        staged.write_all(b"new").unwrap();
        let result = prepare_new_file(&parent, &staged, &staging);
        drop(staged);
        let installed = parent.join("installed");
        if accepted {
            result.unwrap();
            fs::rename(&slot, &installed).unwrap();
            assert_eq!(fs::read(&installed).unwrap(), b"new");
        } else {
            let error = result.unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::Unsupported);
            assert!(error.to_string().contains("inheritable macOS ACL"));
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn macos_refuses_to_create_directories_that_would_inherit_delete_denial() {
    use super::check_directory;

    // SAFETY: geteuid reads the effective user ID without changing process state.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("testing ACL denials requires an unprivileged test runner");
        return;
    }
    let temporary = tempfile::tempdir().unwrap();
    let parent = temporary.path().join("output");
    fs::create_dir(&parent).unwrap();
    let blocker = parent.join("blocker");
    fs::write(&blocker, b"old contents").unwrap();
    macos_chmod(
        &parent,
        &["+a", "everyone deny delete,directory_inherit,only_inherit"],
    );

    let control = parent.join("control");
    fs::create_dir(&control).unwrap();
    let native_refusal = fs::remove_dir(&control).unwrap_err();
    macos_chmod(&control, &["-N"]);
    fs::remove_dir(control).unwrap();
    assert_eq!(native_refusal.kind(), io::ErrorKind::PermissionDenied);

    check_directory(&parent).unwrap();
    let missing = parent.join("implicit");
    for destination in [
        missing.clone(),
        missing.join("nested"),
        blocker.join("nested"),
        blocker.clone(),
    ] {
        let error = check_directory(&destination).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
        assert!(error.to_string().contains("rollback"), "{error}");
    }
    assert!(!missing.exists());
    assert_eq!(fs::read(blocker).unwrap(), b"old contents");
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn publication_refuses_to_hold_outputs_it_cannot_restore() {
    use super::check_retirement;

    #[cfg(target_os = "macos")]
    // SAFETY: geteuid reads the effective user ID without changing process state.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("testing ACL denials requires an unprivileged test runner");
        return;
    }
    let temporary = tempfile::tempdir().unwrap();
    let staging = create_private_directory(temporary.path()).unwrap();
    let replacement = staging.join("replacement");
    fs::write(&replacement, b"new contents").unwrap();

    for (denied, directory) in [("add_file", false), ("add_subdirectory", true)] {
        let parent = temporary.path().join(denied);
        fs::create_dir(&parent).unwrap();
        let file = parent.join("output.html");
        fs::write(&file, b"old contents").unwrap();
        let folder = parent.join("folder");
        fs::create_dir(&folder).unwrap();
        let control = parent.join("control");
        if directory {
            fs::create_dir(&control).unwrap();
        } else {
            fs::write(&control, b"movable contents").unwrap();
        }
        #[cfg(target_os = "macos")]
        macos_chmod(&parent, &["+a", &format!("everyone deny {denied}")]);
        #[cfg(windows)]
        {
            // FILE_ADD_FILE (0x2) and FILE_ADD_SUBDIRECTORY (0x4) apply only to the parent.
            let mask = if directory { "0x4" } else { "0x2" };
            super::windows::set_test_dacl(&parent, &format!("D:P(D;;{mask};;;WD)(A;OICI;FA;;;WD)"))
                .unwrap();
        }

        // Deleting the existing name is allowed even though restoring it is not.
        let held = staging.join(denied);
        fs::rename(&control, &held).unwrap();
        assert_eq!(
            fs::rename(&held, &control).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied,
            "{denied}",
        );

        let (blocked, allowed) = if directory {
            (&folder, &file)
        } else {
            (&file, &folder)
        };
        assert_eq!(
            check_retirement(blocked).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied,
            "{denied}",
        );
        check_retirement(allowed).unwrap();
        #[cfg(target_os = "macos")]
        let result = prepare_replacement(&file, &File::open(&replacement).unwrap());
        #[cfg(windows)]
        let result = prepare_replacement(&file, &replacement);
        if directory {
            result.unwrap();
            #[cfg(target_os = "macos")]
            assert_eq!(
                super::check_directory(&parent.join("new-folder"))
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::PermissionDenied,
            );
        } else {
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
            #[cfg(target_os = "macos")]
            super::check_directory(&parent.join("new-folder")).unwrap();
        }
        assert_eq!(fs::read(file).unwrap(), b"old contents");
        assert!(folder.is_dir());
    }
    assert_eq!(fs::read(replacement).unwrap(), b"new contents");
}

#[cfg(windows)]
#[test]
fn windows_writer_sharing_does_not_imply_rename_sharing() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION;
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

    let temporary = tempfile::tempdir().unwrap();
    let original = temporary.path().join("original");
    let staged = temporary.path().join("staged");
    fs::write(&original, b"old contents").unwrap();
    fs::write(&staged, b"new contents").unwrap();
    let reader = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(&original)
        .unwrap();

    let failure = prepare_replacement(&original, &staged).unwrap_err();
    assert_eq!(failure.raw_os_error(), Some(ERROR_SHARING_VIOLATION as i32));
    assert_eq!(fs::read(&original).unwrap(), b"old contents");
    assert_eq!(fs::read(&staged).unwrap(), b"new contents");
    drop(reader);
}

#[cfg(windows)]
#[test]
fn windows_installs_from_private_staging_with_destination_acl() {
    use super::windows;
    use std::io::Read;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_HIDDEN, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, SetFileAttributesW,
    };

    let temporary = tempfile::tempdir().unwrap();
    let destination = temporary.path().join("output");
    windows::create_test_directory(&destination, "D:P(A;OICI;FA;;;OW)(A;OICI;FR;;;WD)").unwrap();
    let reference = destination.join("reference");
    fs::write(&reference, b"written directly").unwrap();
    let (destination_acl, direct_entries) =
        windows::test_discretionary_snapshot(&reference).unwrap();
    assert!(
        destination_acl.contains(";ID;") && destination_acl.contains(";;;WD)"),
        "direct sibling lacks inherited/Everyone ACEs: {destination_acl:?}"
    );

    let private = create_private_directory(temporary.path()).unwrap();
    let private_directory_acl = windows::test_discretionary_sddl(&private).unwrap();
    assert!(
        private_directory_acl.contains("D:P"),
        "private staging directory: {private_directory_acl:?}"
    );
    assert!(
        !private_directory_acl.contains(";;;WD)"),
        "private staging directory: {private_directory_acl:?}"
    );
    let initial = private.join("initial");
    let replacement = private.join("replacement");
    let backup = private.join("backup");
    let output = destination.join("installed");
    fs::write(&initial, b"first publication").unwrap();
    let private_acl = windows::test_discretionary_sddl(&initial).unwrap();
    assert_ne!(private_acl, destination_acl);

    windows::TRACE_DACL_READBACK.set(true);
    let prepared = prepare_new_file(&destination, &initial);
    windows::TRACE_DACL_READBACK.set(false);
    prepared.unwrap();
    let (staged, staged_entries) = windows::test_discretionary_snapshot(&initial).unwrap();
    direct_entries.compare_staged(&staged_entries);
    fs::rename(&initial, &output).unwrap();
    assert_eq!(fs::read(&output).unwrap(), b"first publication");
    let installed = windows::test_discretionary_sddl(&output).unwrap();
    assert_eq!(
        installed,
        destination_acl,
        "new file: direct={destination_acl:?} staged={staged:?} installed={installed:?} \
          unchanged_by_rename={}",
        staged == installed
    );
    assert_eq!(staged, destination_acl, "new file before rename");

    let wide: Vec<_> = output.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: the file path is NUL-terminated for the duration of the call.
    let success = unsafe {
        SetFileAttributesW(
            wide.as_ptr(),
            FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_ARCHIVE,
        )
    };
    assert_ne!(success, 0, "{}", io::Error::last_os_error());
    let attributes = fs::metadata(&output).unwrap().file_attributes();
    assert_ne!(attributes & FILE_ATTRIBUTE_HIDDEN, 0);

    let mut reader = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .open(&output)
        .unwrap();
    fs::write(&replacement, b"second publication").unwrap();
    prepare_replacement(&output, &replacement).unwrap();
    let staged = windows::test_discretionary_sddl(&replacement).unwrap();
    fs::rename(&output, &backup).unwrap();
    fs::rename(&replacement, &output).unwrap();
    assert_eq!(fs::read(&output).unwrap(), b"second publication");
    let installed = windows::test_discretionary_sddl(&output).unwrap();
    assert_eq!(
        installed, destination_acl,
        "replacement: direct={destination_acl:?} staged={staged:?} installed={installed:?}"
    );
    assert_eq!(staged, destination_acl, "replacement before rename");
    assert_eq!(fs::metadata(&output).unwrap().file_attributes(), attributes);
    let mut old_bytes = Vec::new();
    reader.read_to_end(&mut old_bytes).unwrap();
    assert_eq!(old_bytes, b"first publication");
}

#[cfg(windows)]
#[test]
fn windows_replacement_preserves_the_directly_written_leaf_not_its_parent() {
    check_windows_leaf_replacement(false);
}

#[cfg(windows)]
#[test]
fn windows_replacement_preserves_protection_and_refuses_denied_writes() {
    check_windows_leaf_replacement(true);
}

#[cfg(windows)]
fn check_windows_leaf_replacement(protected: bool) {
    use super::windows::{create_test_directory, set_test_dacl, test_discretionary_sddl};

    let temporary = tempfile::tempdir().unwrap();
    let destination = temporary.path().join("output");
    create_test_directory(&destination, "D:P(A;OICI;FA;;;OW)(A;OICI;FR;;;WD)").unwrap();
    let private = create_private_directory(temporary.path()).unwrap();
    let private_acl = test_discretionary_sddl(&private).unwrap();
    let slot = private.join("slot");

    let name = if protected {
        "protected"
    } else {
        ".moth_manifest"
    };
    // Seed each leaf directly, without going through the publication setter.
    let output = destination.join(name);
    fs::write(&output, b"direct").unwrap();
    if protected {
        set_test_dacl(&output, "D:P(D;;0x20;;;WD)(A;;FA;;;OW)").unwrap();
    }
    let expected = test_discretionary_sddl(&output).unwrap();
    if protected {
        assert!(
            expected.contains("D:P") && expected.contains("(D;"),
            "protected seed lacks protection or deny ACE: {expected:?}"
        );
    } else {
        assert!(expected.contains(";ID;"), "no inherited ACE: {expected:?}");
    }
    let backup = private.join(name);
    fs::write(&slot, b"replacement").unwrap();
    let before = test_discretionary_sddl(&slot).unwrap();
    assert_ne!(before, expected);
    eprintln!("replacement protected={protected}: direct={expected:?} before={before:?}");
    prepare_replacement(&output, &slot).unwrap();
    let staged = test_discretionary_sddl(&slot).unwrap();
    assert_eq!(staged, expected, "staged replacement versus direct leaf");
    assert_eq!(test_discretionary_sddl(&private).unwrap(), private_acl);
    fs::rename(&output, &backup).unwrap();
    fs::rename(&slot, &output).unwrap();
    let installed = test_discretionary_sddl(&output).unwrap();
    assert_eq!(
        installed, expected,
        "installed replacement, staged={staged:?}"
    );
    assert_eq!(test_discretionary_sddl(&backup).unwrap(), expected);
    assert_eq!(fs::read(&output).unwrap(), b"replacement");
    // An AI-clear direct seed must not hide the setter's readback evidence.
    if !protected {
        assert!(
            expected.contains("D:AI"),
            "expected direct AI: direct={expected:?} staged={staged:?} installed={installed:?}"
        );
        return;
    }

    // FILE_WRITE_DATA is refused even though the directory still permits replacement.
    set_test_dacl(&output, "D:P(D;;0x2;;;WD)(A;;FA;;;OW)").unwrap();
    let denied = test_discretionary_sddl(&output).unwrap();
    fs::write(&slot, b"forbidden").unwrap();
    let untouched = test_discretionary_sddl(&slot).unwrap();
    let error = prepare_replacement(&output, &slot).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(test_discretionary_sddl(&output).unwrap(), denied);
    assert_eq!(test_discretionary_sddl(&slot).unwrap(), untouched);
    assert_eq!(fs::read(&output).unwrap(), b"replacement");
    assert_eq!(fs::read(&slot).unwrap(), b"forbidden");
}

#[cfg(windows)]
#[test]
fn windows_staging_uses_one_reserved_native_spelling() {
    use super::super::is_publication_path;
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};
    use std::ptr;
    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;

    let temporary = tempfile::tempdir().unwrap();
    let parent = temporary.path().join("MiXeD Parent");
    fs::create_dir(&parent).unwrap();
    let private = create_private_directory(&parent).unwrap();
    assert_eq!(
        private.parent(),
        Some(parent.canonicalize().unwrap().as_path())
    );

    let entry = fs::read_dir(&parent).unwrap().next().unwrap().unwrap();
    let name = entry.file_name();
    let name_bytes = name.as_encoded_bytes();
    assert_eq!(name_bytes.len(), 12);
    assert!(name_bytes.starts_with(b"_MP") && name_bytes.ends_with(b".PB~"));
    assert!(
        name_bytes[3..8]
            .iter()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
    );
    assert_eq!(private.file_name(), Some(name.as_os_str()));

    let wide: Vec<_> = private.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: wide is NUL-terminated. A null output asks for the required buffer size.
    let length = unsafe { GetShortPathNameW(wide.as_ptr(), ptr::null_mut(), 0) };
    assert_ne!(length, 0, "{}", io::Error::last_os_error());
    let mut short = vec![0; length as usize];
    // SAFETY: short is writable for the declared size and wide remains live.
    let copied = unsafe { GetShortPathNameW(wide.as_ptr(), short.as_mut_ptr(), length) };
    assert!(
        copied > 0 && copied < length,
        "{}",
        io::Error::last_os_error()
    );
    let short = PathBuf::from(OsString::from_wide(&short[..copied as usize]));
    assert_eq!(short.file_name(), Some(name.as_os_str()));

    fs::remove_dir(&private).unwrap();
    assert!(is_publication_path(&short));
    assert!(is_publication_path(&private.join("backup")));
    assert!(is_publication_path(Path::new("_mp123az.pb~")));
    assert!(is_publication_path(Path::new(
        "_moth-publish-0123456789abcdef~"
    )));
    for unrelated in ["_MP123456.PB~", "_MP12345.PB", "_MP1234!.PB~"] {
        assert!(!is_publication_path(Path::new(unrelated)), "{unrelated}");
    }
}

#[cfg(windows)]
#[test]
fn windows_refuses_inherited_compression_on_either_side_before_install() {
    use std::mem::size_of_val;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;
    use std::ptr;
    use windows_sys::Win32::Foundation::{ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED};
    use windows_sys::Win32::Storage::FileSystem::{
        COMPRESSION_FORMAT_DEFAULT, COMPRESSION_FORMAT_NONE, FILE_ATTRIBUTE_COMPRESSED,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;

    let set_compression = |directory: &Path, format: u16| -> io::Result<()> {
        // Win32's FSCTL_SET_COMPRESSION, taking one u16 format and returning no data.
        const FSCTL_SET_COMPRESSION: u32 = 0x0009_c040;
        let directory = fs::OpenOptions::new()
            .access_mode(FILE_GENERIC_READ | FILE_GENERIC_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(directory)?;
        let mut returned = 0;
        // SAFETY: the handle is synchronous and the fixed-size input and byte count are live.
        let result = unsafe {
            DeviceIoControl(
                directory.as_raw_handle(),
                FSCTL_SET_COMPRESSION,
                ptr::from_ref(&format).cast(),
                size_of_val(&format) as u32,
                ptr::null_mut(),
                0,
                &mut returned,
                ptr::null_mut(),
            )
        };
        if result == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    };

    let temporary = tempfile::tempdir().unwrap();
    let compressed = temporary.path().join("compressed");
    let uncompressed = temporary.path().join("uncompressed");
    fs::create_dir(&compressed).unwrap();
    fs::create_dir(&uncompressed).unwrap();
    match set_compression(&compressed, COMPRESSION_FORMAT_DEFAULT) {
        Err(error)
            if matches!(
                error.raw_os_error().map(|code| code as u32),
                Some(ERROR_INVALID_FUNCTION | ERROR_NOT_SUPPORTED)
            ) =>
        {
            eprintln!("the test volume does not support native file compression");
            return;
        }
        result => result.unwrap(),
    }
    set_compression(&uncompressed, COMPRESSION_FORMAT_NONE).unwrap();
    for (staging_parent, destination, staged_is_compressed, reason) in [
        (&uncompressed, &compressed, false, "destination"),
        (&compressed, &uncompressed, true, "staged file"),
    ] {
        let private = create_private_directory(staging_parent).unwrap();
        let slot = private.join("slot");
        fs::write(&slot, b"new contents").unwrap();
        assert_eq!(
            fs::metadata(&slot).unwrap().file_attributes() & FILE_ATTRIBUTE_COMPRESSED != 0,
            staged_is_compressed,
        );

        let error = prepare_new_file(destination, &slot).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
        assert!(error.to_string().contains(reason), "{error}");
        assert_eq!(fs::read(&slot).unwrap(), b"new contents");
    }

    set_compression(&compressed, COMPRESSION_FORMAT_NONE).unwrap();
    let private = create_private_directory(&uncompressed).unwrap();
    let slot = private.join("retry");
    let output = compressed.join("installed");
    fs::write(&slot, b"new contents").unwrap();
    prepare_new_file(&compressed, &slot).unwrap();
    fs::rename(slot, &output).unwrap();
    assert_eq!(fs::read(output).unwrap(), b"new contents");
}

#[cfg(windows)]
#[test]
fn windows_preflights_rollback_against_the_leaf_and_immediate_parent_acl() {
    use super::super::{WriteMode, publication::Publication};
    use super::windows;

    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("output");
    fs::create_dir(&root).unwrap();
    let staging = create_private_directory(temporary.path()).unwrap();
    for (name, parent_delete, leaf_delete) in [
        ("leaf-delete", "", "SD"),
        ("parent-delete-child", "DT", ""),
        ("neither", "", ""),
    ] {
        let destination = root.join(name);
        // SD is DELETE. DT is 0x40, FILE_DELETE_CHILD for a directory.
        // The inheritable directory ACE deliberately omits FILE_DELETE_CHILD.
        let sddl = format!(
            "D:P(A;;FRFWFXSD{parent_delete};;;WD)(A;CIIO;FRFWFXSD;;;WD)(A;OIIO;FR{leaf_delete};;;WD)"
        );
        windows::create_test_directory(&destination, &sddl).unwrap();
        let slot = staging.join(name);
        fs::write(&slot, b"new contents").unwrap();

        let result = prepare_new_file(&destination, &slot);
        if name == "neither" {
            let error = result.unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
            assert!(error.to_string().contains("rollback"), "{error}");
        } else {
            result.unwrap();
            let output = destination.join("installed");
            fs::rename(&slot, &output).unwrap();
            assert_eq!(fs::read(&output).unwrap(), b"new contents");
            fs::remove_file(output).unwrap();
        }
    }

    let original = root.join("existing");
    fs::write(&original, b"old contents").unwrap();
    let original_acl = windows::test_discretionary_sddl(&original).unwrap();
    let mut batch = Publication::new(&root).unwrap();
    let staged = batch
        .stage(&original, b"replacement", WriteMode::AlwaysWrite)
        .unwrap()
        .unwrap();
    batch.install(&original, staged).unwrap();
    assert_eq!(fs::read(&original).unwrap(), b"replacement");
    assert_eq!(
        windows::test_discretionary_sddl(&original).unwrap(),
        original_acl
    );
    let missing = root.join("parent-delete-child").join("missing");
    let output = missing.join("new-file");
    let error = batch
        .stage(&output, b"new contents", WriteMode::AlwaysWrite)
        .err()
        .expect("an ancestor's non-inheritable FILE_DELETE_CHILD must not permit staging");
    let failure = batch.abort(error);
    assert!(
        failure
            .message
            .contains("would prevent rollback from deleting the new file"),
        "{}",
        failure.message
    );
    assert_eq!(fs::read(&original).unwrap(), b"old contents");
    assert_eq!(
        windows::test_discretionary_sddl(&original).unwrap(),
        original_acl
    );
    let locked = root.join("create-only");
    windows::create_test_directory(
        &locked,
        "D:P(A;;FRFWFXSD;;;WD)(A;CIIO;FRFWFX;;;WD)(A;OIIO;FRSD;;;WD)",
    )
    .unwrap();
    let child = locked.join("directory");
    let refusal = super::check_directory(&child).unwrap_err();
    assert_eq!(refusal.kind(), io::ErrorKind::PermissionDenied);
    assert!(refusal.to_string().contains("deleting a new directory"));
    assert!(!child.exists());
    assert!(!missing.exists());
}

#[cfg(windows)]
#[test]
fn windows_rejects_extended_attributes_before_replacement() {
    use super::windows;

    let temporary = tempfile::tempdir().unwrap();
    let original = temporary.path().join("original");
    let staged = temporary.path().join("staged");
    fs::write(&original, b"old contents").unwrap();
    fs::write(&staged, b"new contents").unwrap();
    let file = fs::OpenOptions::new().write(true).open(&original).unwrap();
    windows::set_test_extended_attribute(&file).unwrap();
    drop(file);

    let error = prepare_replacement(&original, &staged).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert!(error.to_string().contains("extended attributes"), "{error}");
    assert_eq!(fs::read(&original).unwrap(), b"old contents");
    assert_eq!(fs::read(&staged).unwrap(), b"new contents");
}

#[cfg(windows)]
#[test]
fn windows_rejects_alternate_streams_before_replacement() {
    let temporary = tempfile::tempdir().unwrap();
    let original = temporary.path().join("original");
    let stream = temporary.path().join("original:attachment");
    let staged = temporary.path().join("staged");
    fs::write(&original, b"old contents").unwrap();
    fs::write(&stream, b"attached information").unwrap();
    fs::write(&staged, b"new contents").unwrap();

    assert_eq!(
        prepare_replacement(&original, &staged).unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
    assert_eq!(fs::read(&stream).unwrap(), b"attached information");
    assert_eq!(fs::read(&original).unwrap(), b"old contents");
}
