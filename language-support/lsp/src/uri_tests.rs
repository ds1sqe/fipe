use super::*;

fn parsed(text: &str) -> Option<PathBuf> {
    text.parse().ok().and_then(|uri| path(&uri))
}

#[test]
fn uri_components_are_not_filename_suffixes() {
    for uri in [
        "https://localhost/a",
        "file:///a?query",
        "file:///a#fragment",
        "file://user@localhost/a",
        "file://localhost:80/a",
        "file:///a%00b",
        "file:///a%FF",
        "file:///a%GG",
        "file://local%2Fhost/a",
    ] {
        assert_eq!(parsed(uri), None, "{uri}");
    }
}

#[test]
#[should_panic(expected = "file URI requires an absolute")]
fn relative_paths_do_not_become_authorities() {
    let _ = of(Path::new("relative.fipe"));
}

#[cfg(not(windows))]
#[test]
fn unix_paths_preserve_filename_bytes_and_backslashes() {
    let file = Path::new("/tmp/é # % ? \\.fipe");
    let uri = "file:///tmp/%C3%A9%20%23%20%25%20%3F%20%5C.fipe";
    assert_eq!(of(file).as_str(), uri);
    assert_eq!(parsed(uri), Some(file.to_path_buf()));
    assert_eq!(
        parsed("file://localhost/tmp/a"),
        Some(PathBuf::from("/tmp/a"))
    );
    for uri in [
        "file://localhostevil/tmp/a",
        "file://server/share/a",
        "file:relative",
    ] {
        assert_eq!(parsed(uri), None);
    }
    assert!(!same_path(
        Path::new("/missing/link"),
        Path::new("/missing/target")
    ));
}

#[cfg(unix)]
#[test]
fn an_edit_address_names_the_exact_file() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

    let bytes = Path::new(OsStr::from_bytes(b"/file-\xff.fipe"));
    let text = Path::new("/file-�.fipe");
    assert_eq!(of(bytes), of(text));
    assert!(for_edit(bytes).is_none());
    assert!(for_edit(Path::new("relative.fipe")).is_none());
    for file in [text, Path::new("/café %FF\\\t\n.fipe")] {
        assert_eq!(for_edit(file), Some(of(file)));
    }
}

#[cfg(windows)]
#[test]
fn an_edit_preserves_disk_and_share_paths() {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};

    for file in [
        Path::new(r"D:\dir space\file.fipe"),
        Path::new(r"\\?\D:\dir space\file.fipe"),
        Path::new(r"\\server\share\file.fipe"),
        Path::new(r"\\?\UNC\server\share\file.fipe"),
    ] {
        assert_eq!(for_edit(file), Some(of(file)));
    }
    let mut name = OsString::from("D:\\letter-");
    name.push(OsString::from_wide(&[0xd800]));
    name.push(".fipe");
    assert!(for_edit(Path::new(&name)).is_none());
    assert!(for_edit(Path::new(r"\\.\COM1")).is_none());
}

#[cfg(windows)]
#[test]
fn windows_drive_paths_use_standard_file_uris() {
    let file = Path::new(r"D:\dir space\é#%.fipe");
    let uri = "file:///D:/dir%20space/%C3%A9%23%25.fipe";
    assert_eq!(of(file).as_str(), uri);
    assert_eq!(of(Path::new(r"\\?\D:\dir space\é#%.fipe")).as_str(), uri);
    assert_eq!(parsed(uri), Some(file.to_path_buf()));
    assert_eq!(
        parsed("file://localhost/D:/dir%20space/%C3%A9%23%25.fipe"),
        Some(file.to_path_buf())
    );
    assert_eq!(
        parsed("file:///D%3A/dir%20space/%C3%A9%23%25.fipe"),
        Some(file.to_path_buf())
    );
    assert_eq!(
        parsed("file:///D:/name%23%3F.fipe"),
        Some(PathBuf::from(r"D:\name#?.fipe"))
    );
    assert!(same_path(
        Path::new(r"D:\missing\selected.fipi"),
        Path::new(r"\\?\D:\missing\selected.fipi")
    ));
    assert!(!same_path(
        Path::new(r"D:\missing\link.fipi"),
        Path::new(r"D:\missing\target.fipi")
    ));
    for uri in [
        "file:///relative",
        "file:///D:relative",
        "file:///D:/a?query",
        "file:///D:/a#fragment",
    ] {
        assert_eq!(parsed(uri), None);
    }
}

#[cfg(windows)]
#[test]
fn windows_unc_paths_keep_the_complete_authority() {
    let file = Path::new(r"\\server\share name\é#%.fipe");
    let uri = "file://server/share%20name/%C3%A9%23%25.fipe";
    assert_eq!(of(file).as_str(), uri);
    assert_eq!(
        of(Path::new(r"\\?\UNC\server\share name\é#%.fipe")).as_str(),
        uri
    );
    assert_eq!(parsed(uri), Some(file.to_path_buf()));
    assert_eq!(
        parsed("file://localhost/share/a"),
        Some(PathBuf::from(r"\\localhost\share\a"))
    );
    assert_eq!(
        of(Path::new(r"\\localhost\share\a")).as_str(),
        "file://localhost/share/a"
    );
    assert_eq!(
        parsed("file://localhostevil/share/a"),
        Some(PathBuf::from(r"\\localhostevil\share\a"))
    );
    assert!(same_path(
        Path::new(r"\\server\share\missing.fipi"),
        Path::new(r"\\?\UNC\server\share\missing.fipi")
    ));
    for uri in [
        "file://server/",
        "file://server",
        "file://server/../a",
        "file://server:80/share/a",
        "file://user@server/share/a",
    ] {
        assert_eq!(parsed(uri), None);
    }
}

#[cfg(windows)]
#[test]
#[should_panic(expected = "file URI requires an absolute")]
fn windows_non_disk_verbatim_paths_are_unsupported() {
    let _ = of(Path::new(r"\\?\Volume{unrelated-device}\file.fipe"));
}

#[cfg(windows)]
#[test]
#[should_panic(expected = "file URI requires an absolute")]
fn windows_devices_do_not_become_file_authorities() {
    let _ = of(Path::new(r"\\.\COM1"));
}
