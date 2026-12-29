//! Gets files from the internet with the tools that Windows brings along. MicStrip only goes online when
//! somebody clicks a button for it: to set up the virtual cable, and to look for updates.

use std::{env, fs, io, path::PathBuf, process::Command, time::UNIX_EPOCH};

/// A program in Windows' own folder. One with the same name in the search path may be something else.
pub fn tool(name: &str) -> Command {
    let system = PathBuf::from(env::var_os("SystemRoot").unwrap_or("C:\\Windows".into())).join("System32");
    #[allow(unused_mut)]
    let mut command = Command::new(system.join(name));
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000); // no console window
    command
}

/// Waits until all of it is there, so it's for a thread of its own.
pub fn get(address: &str) -> io::Result<Vec<u8>> {
    // The first option ignores the settings that somebody may have made for curl.
    let options = ["--disable", "--fail", "--silent", "--show-error", "--location", "--proto", "=https"];
    let got = tool("curl.exe").args(options).args(["--connect-timeout", "15", "--max-time", "900", address]).output()?;
    if got.status.success() { Ok(got.stdout) } else { Err(io::Error::other(String::from_utf8_lossy(&got.stderr).trim())) }
}

/// Unpacks a zip file. Gives a folder that is always new, so nothing else can be waiting in it.
pub fn unzip(package: &[u8]) -> io::Result<PathBuf> {
    let now = UNIX_EPOCH.elapsed().unwrap_or_default().as_nanos();
    let folder = env::temp_dir().join(format!("micstrip-{now}"));
    fs::create_dir(&folder)?;
    fs::write(folder.join("package.zip"), package)?;
    let unpacked = tool("tar.exe").args(["-xf", "package.zip"]).current_dir(&folder).status()?;
    if unpacked.success() { Ok(folder) } else { Err(io::Error::other("The download can't be unpacked.")) }
}
