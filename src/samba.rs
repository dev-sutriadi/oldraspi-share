//! The Windows network folder. The window runs `sudo rshare --helper ...`, so only this file runs
//! with root rights, and it takes nothing but "on with this folder" and "off".

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Installed only when somebody turns the Windows folder on, so that other systems stay small.
const PACKAGES: [&str; 3] = ["samba-server", "samba-server-openrc", "samba-common-tools"];
const CONF: &str = "/etc/samba/smb.conf";
const MARK: &str = "# Ditulis oleh Ruztpi Berbagi (rshare)";
pub const SHARE: &str = "Berbagi";
/// Exit status of a request that failed after sudo accepted the password.
pub const FAILED: i32 = 3;

/// True when the server is running, however it was started.
pub fn running() -> bool {
    let Ok(dir) = std::fs::read_dir("/proc") else { return false };
    dir.flatten().any(|e| std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| c == "smbd\n"))
}

/// The folder in the configuration that this program wrote.
pub fn folder() -> Option<PathBuf> {
    let text = std::fs::read_to_string(CONF).ok()?;
    let ours = text.starts_with(MARK);
    text.lines().find_map(|l| l.trim().strip_prefix("path = ")).filter(|_| ours).map(PathBuf::from)
}

pub fn installed() -> bool {
    ["/usr/sbin/smbd", "/usr/bin/smbpasswd", "/etc/init.d/samba"].iter().all(|p| Path::new(p).exists())
}

/// Folders that may be shared: under the home folder (not the whole of it, nothing hidden), or on a
/// USB drive. No characters that would change the meaning of the configuration.
pub fn folder_ok(dir: &Path, home: &Path) -> bool {
    let Some(text) = dir.to_str() else { return false };
    let under = |base: &Path| dir.strip_prefix(base).is_ok_and(|rest| !rest.as_os_str().is_empty());
    let hidden = dir.components().any(|c| c.as_os_str().to_string_lossy().starts_with('.'));
    !text.chars().any(|c| c.is_control() || c == '%' || c == '"' || c == '\\')
        && text.trim() == text
        && !hidden
        && (under(home) || under(Path::new("/media")) || under(Path::new("/mnt")))
}

fn config(dir: &str, user: &str) -> String {
    format!(
        "{MARK}\n\
         [global]\n\
         \tworkgroup = WORKGROUP\n\
         \tserver string = Ruztpi\n\
         \tserver role = standalone server\n\
         \tserver min protocol = SMB2_02\n\
         \tmap to guest = never\n\
         \thosts allow = 127. 10. 172.16.0.0/12 192.168. 169.254.\n\
         \thosts deny = ALL\n\
         \tload printers = no\n\
         \tprinting = bsd\n\
         \tprintcap name = /dev/null\n\
         \tdisable spoolss = yes\n\
         \tlog level = 0\n\
         \n\
         [{SHARE}]\n\
         \tpath = {dir}\n\
         \tvalid users = {user}\n\
         \tforce user = {user}\n\
         \tread only = no\n\
         \tmap archive = no\n\
         \tcreate mask = 0644\n\
         \tdirectory mask = 0755\n\
         \tbrowseable = yes\n\
         \thide dot files = yes\n\
         \tveto files = /.*/\n"
    )
}

/// Home folder of a user that may own a share: an ordinary account.
fn home_of(passwd: &str, user: &str) -> Option<PathBuf> {
    passwd.lines().find_map(|l| {
        let f: Vec<&str> = l.split(':').collect();
        let ordinary = f.len() == 7 && f[0] == user && f[2].parse::<u32>().is_ok_and(|u| u >= 1000);
        ordinary.then(|| PathBuf::from(f[5]))
    })
}

fn run(cmd: &str, args: &[&str], input: &str) -> Result<(), String> {
    let err = |e: std::io::Error| format!("{cmd}: {e}");
    let mut child = Command::new(cmd)
        .args(args)
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .stdin(Stdio::piped())
        // smbd would keep a pipe open for as long as it runs.
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(err)?;
    if let Some(mut to) = child.stdin.take() {
        let _ = to.write_all(input.as_bytes());
    }
    let status = child.wait().map_err(err)?;
    status.success().then_some(()).ok_or_else(|| format!("{cmd} {}: {status}", args.join(" ")))
}

fn on(folder: &str, password: &str) -> Result<(), String> {
    let user = std::env::var("SUDO_USER").map_err(|_| "no SUDO_USER".to_string())?;
    let passwd = std::fs::read_to_string("/etc/passwd").map_err(|e| e.to_string())?;
    let home = home_of(&passwd, &user).ok_or("not an ordinary user")?;
    let dir = Path::new(folder).canonicalize().map_err(|e| format!("{folder}: {e}"))?;
    if !dir.is_dir() || !folder_ok(&dir, &home) {
        return Err(format!("folder not allowed: {folder}"));
    }
    if password.len() < 8 || password.chars().any(char::is_control) {
        return Err("password".into());
    }
    if !installed() {
        let mut add = vec!["add"];
        add.extend(PACKAGES);
        run("apk", &add, "")?;
    }
    // The file that came with the package is kept once, under another name.
    let old = std::fs::read_to_string(CONF).unwrap_or_default();
    if !old.is_empty() && !old.starts_with(MARK) && !Path::new("/etc/samba/smb.conf.asli").exists() {
        std::fs::write("/etc/samba/smb.conf.asli", old).map_err(|e| e.to_string())?;
    }
    std::fs::create_dir_all("/etc/samba").map_err(|e| e.to_string())?;
    let dir = dir.to_str().ok_or("folder name")?;
    std::fs::write(CONF, config(dir, &user)).map_err(|e| format!("{CONF}: {e}"))?;
    run("smbpasswd", &["-s", "-a", &user], &format!("{password}\n{password}\n"))?;
    run("rc-service", &["samba", "restart"], "")
}

/// `rshare --helper on FOLDER` (the share password on standard input) or `rshare --helper off`.
pub fn helper(args: &[String]) -> i32 {
    let result = match args {
        [what, folder] if what == "on" => {
            let mut password = String::new();
            let read = std::io::stdin().lock().read_line(&mut password);
            read.map_err(|e| e.to_string()).and_then(|_| on(folder, password.trim_end_matches('\n')))
        }
        // Not started at boot, so stopping it is all that "off" needs.
        [what] if what == "off" => run("rc-service", &["samba", "stop"], ""),
        _ => Err("unknown request".into()),
    };
    match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            FAILED
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_may_be_shared() {
        let home = Path::new("/home/pi");
        for ok in ["/home/pi/Berbagi", "/home/pi/Dokumen/Foto Lama", "/media/USB", "/mnt/data"] {
            assert!(folder_ok(Path::new(ok), home), "{ok}");
        }
        for no in [
            "/",
            "/etc",
            "/home/pi",
            "/home/pi/.ssh",
            "/home/pi/.config/x",
            "/media",
            "/home/lain/x",
            "/home/pi/a\nguest ok = yes",
            "/home/pi/%U",
        ] {
            assert!(!folder_ok(Path::new(no), home), "{no}");
        }
        let passwd = "root:x:0:0:root:/root:/bin/sh\npi:x:1000:100::/home/pi:/bin/ash\n";
        assert_eq!(home_of(passwd, "pi"), Some(home.into()));
        assert_eq!(home_of(passwd, "root"), None);
        assert!(config("/home/pi/Berbagi", "pi").contains("valid users = pi\n"));
    }
}
