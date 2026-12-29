//! Looks for a newer release on GitHub and puts it in the place of this program. Only when asked.

use crate::download;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::{env, fs, io};

const LATEST: &str = "https://api.github.com/repos/christian45410/MicStrip/releases/latest";
const DOWNLOADS: &str = "https://github.com/christian45410/MicStrip/releases/download/";
pub const PAGE: &str = "https://github.com/christian45410/MicStrip/releases/latest";
const PROGRAM: &str = "micstrip.exe";

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    /// "sha256:" and the checksum, which GitHub makes when a file is uploaded
    digest: Option<String>,
}

#[derive(Debug, PartialEq)]
pub struct Update {
    pub version: String,
    address: String,
    checksum: String,
}

/// The newest release, if it's newer than this program.
pub fn check() -> io::Result<Option<Update>> {
    newer(&download::get(LATEST)?, env!("CARGO_PKG_VERSION"))
}

fn newer(answer: &[u8], current: &str) -> io::Result<Option<Update>> {
    let release: Release = serde_json::from_slice(answer)?;
    let version = release.tag_name.trim_start_matches('v');
    let number = |version: &str| version.split('.').map(|part| part.parse().ok()).collect::<Option<Vec<u32>>>();
    let latest = number(version).ok_or_else(|| io::Error::other(format!("“{version}” isn't a version.")))?;
    if Some(latest) <= number(current) {
        return Ok(None);
    }
    let asset = release.assets.into_iter().find(|a| ["micstrip.zip", PROGRAM].contains(&a.name.to_lowercase().as_str()));
    asset
        .filter(|asset| asset.browser_download_url.starts_with(DOWNLOADS))
        .and_then(|asset| Some((asset.browser_download_url, asset.digest?.strip_prefix("sha256:")?.to_owned())))
        .map(|(address, checksum)| Some(Update { version: version.to_owned(), address, checksum }))
        .ok_or_else(|| io::Error::other(format!("Version {version} has no program to download yet.")))
}

/// Downloads the update and puts it in the place of this program. It counts from the next start on.
pub fn install(update: &Update) -> io::Result<()> {
    let mut data = download::get(&update.address)?;
    if !sha256(&data)?.eq_ignore_ascii_case(&update.checksum) {
        return Err(io::Error::other("The download is damaged."));
    }
    if data.starts_with(b"PK") {
        let folder = download::unzip(&data)?;
        data = find(&folder)?;
        let _ = fs::remove_dir_all(folder);
    }
    if !data.starts_with(b"MZ") {
        return Err(io::Error::other("The download isn't a program."));
    }
    replace(&env::current_exe()?, &data)
}

/// The program in a folder that was unpacked, or in a folder in there.
fn find(folder: &Path) -> io::Result<Vec<u8>> {
    let inner = fs::read_dir(folder)?.flatten().map(|entry| entry.path()).filter(|path| path.is_dir());
    let mut places = std::iter::once(folder.to_owned()).chain(inner).map(|folder| folder.join(PROGRAM));
    fs::read(places.find(|path| path.exists()).ok_or_else(|| io::Error::other(format!("There is no {PROGRAM} in the download.")))?)
}

/// Where the program is that was replaced
fn old(program: &Path) -> PathBuf {
    program.with_extension("old")
}

/// Windows doesn't let a running program be overwritten, but it can get another name.
fn replace(program: &Path, data: &[u8]) -> io::Result<()> {
    let new = program.with_extension("new");
    fs::write(&new, data)?;
    let _ = fs::remove_file(old(program));
    let replaced = fs::rename(program, old(program)).and_then(|()| {
        fs::rename(&new, program).inspect_err(|_| _ = fs::rename(old(program), program)) // better the old one than none
    });
    replaced.inspect_err(|_| _ = fs::remove_file(new))
}

/// Deletes what the last update left. It was still running then.
pub fn clean_up() {
    if let Ok(program) = env::current_exe() {
        let _ = fs::remove_file(old(&program));
    }
}

#[cfg(windows)]
fn sha256(data: &[u8]) -> io::Result<String> {
    use windows::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
    let mut hash = [0; 32];
    unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut hash) }.ok()?;
    Ok(hash.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(not(windows))]
fn sha256(_: &[u8]) -> io::Result<String> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, name: &str, digest: &str) -> String {
        format!(
            r#"{{"tag_name":"{tag}","extra":1,"assets":[
                {{"name":"notes.txt","browser_download_url":"{DOWNLOADS}notes.txt","digest":null}},
                {{"name":"{name}","browser_download_url":"{DOWNLOADS}{tag}/{name}","digest":{digest}}}]}}"#
        )
    }

    #[test]
    fn only_a_newer_release_with_a_checksum_is_an_update() {
        let sum = r#""sha256:abc""#;
        let found = |answer: String| newer(answer.as_bytes(), "0.9.1");
        for (tag, is_newer) in [("v0.9.1", false), ("v0.9.0", false), ("0.10.0", true), ("v0.9.2", true), ("v1.0", true)] {
            assert_eq!(found(release(tag, "MicStrip.zip", sum)).unwrap().is_some(), is_newer, "{tag}");
        }
        let update = found(release("v1.0.0", "micstrip.exe", sum)).unwrap().unwrap();
        let address = format!("{DOWNLOADS}v1.0.0/micstrip.exe");
        assert_eq!(update, Update { version: "1.0.0".into(), address, checksum: "abc".into() });
        assert!(found(release("v1.0.0", "micstrip.exe", "null")).is_err());
        assert!(found(release("v1.0.0", "other.exe", sum)).is_err());
        assert!(found(release("v1.0.0", "micstrip.exe", sum).replace(DOWNLOADS, "https://example.com/")).is_err());
        assert!(found(release("nightly", "micstrip.exe", sum)).is_err());
        assert!(found(r#"{"message":"Not Found"}"#.into()).is_err());
    }

    #[test]
    fn replacing_keeps_the_old_program_until_the_next_start() {
        let folder = env::temp_dir().join(format!("micstrip-replace-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let program = folder.join("My MicStrip.exe");
        fs::write(&program, "one").unwrap();
        for (new, before) in [("two", "one"), ("three", "two")] {
            replace(&program, new.as_bytes()).unwrap();
            assert_eq!(fs::read_to_string(&program).unwrap(), new);
            assert_eq!(fs::read_to_string(old(&program)).unwrap(), before);
        }
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 2);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    #[cfg(windows)]
    fn checksums_are_right() {
        assert_eq!(sha256(b"abc").unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    /// Asks GitHub: `cargo test online -- --ignored`
    #[test]
    #[ignore]
    fn online_there_is_a_release() {
        let update = newer(&download::get(LATEST).unwrap(), "0.0.1").unwrap().unwrap();
        assert_eq!(sha256(&download::get(&update.address).unwrap()).unwrap(), update.checksum);
    }
}
