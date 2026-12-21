//! Installing the `parla` command never needs elevation and never replaces a
//! command the user already owns.

use mcp::cli_install::{InstallStatus, Installer};

#[cfg(unix)]
#[test]
fn install_and_uninstall_manage_only_our_symlink() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("parla-app");
    let link = dir.path().join("bin").join("parla");
    std::fs::write(&exe, "app").unwrap();
    let installer = Installer::new(&exe, &link);

    assert_eq!(installer.status(), InstallStatus::NotInstalled);
    installer.install().unwrap();
    assert_eq!(std::fs::read_link(&link).unwrap(), exe);
    assert_eq!(installer.status(), InstallStatus::Installed);

    // Installing twice is safe, and uninstall removes the link but not the app.
    installer.install().unwrap();
    installer.uninstall().unwrap();
    assert_eq!(installer.status(), InstallStatus::NotInstalled);
    assert!(exe.is_file());
    installer.uninstall().unwrap();
}

#[cfg(unix)]
#[test]
fn install_and_uninstall_refuse_an_existing_command() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("parla-app");
    let other = dir.path().join("other-app");
    let link = dir.path().join("bin").join("parla");
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::fs::write(&exe, "app").unwrap();
    std::fs::write(&other, "other").unwrap();
    std::os::unix::fs::symlink(&other, &link).unwrap();
    let installer = Installer::new(&exe, &link);

    assert_eq!(installer.status(), InstallStatus::Occupied);
    assert_eq!(
        installer.install().unwrap_err().kind(),
        std::io::ErrorKind::AlreadyExists
    );
    assert_eq!(
        installer.uninstall().unwrap_err().kind(),
        std::io::ErrorKind::AlreadyExists
    );
    assert_eq!(std::fs::read_link(&link).unwrap(), other);
}

#[test]
fn windows_path_update_adds_and_removes_only_the_install_dir() {
    let existing = r"C:\Tools;C:\Apps\Parla\bin;C:\Other";
    let bin = std::path::Path::new(r"C:\Apps\Parla\bin");
    assert_eq!(
        mcp::cli_install::windows_path_without(existing, bin),
        r"C:\Tools;C:\Other"
    );
    assert_eq!(
        mcp::cli_install::windows_path_with(r"C:\Tools", bin),
        r"C:\Tools;C:\Apps\Parla\bin"
    );
    assert_eq!(
        mcp::cli_install::windows_path_with(existing, bin),
        existing
    );
}
