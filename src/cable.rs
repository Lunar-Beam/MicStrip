//! VB-CABLE, the virtual cable that brings the voice to other apps. Only signed drivers can add a
//! microphone to Windows. This one is by VB-Audio, who let apps bring the unmodified package along:
//! https://vb-audio.com/Services/licensing.htm

use std::{io, path::PathBuf};

/// Unpacks VB-Audio's setup and gives the path of the program to start.
#[cfg(windows)]
pub fn unpack() -> io::Result<PathBuf> {
    use std::{env, fs, os::windows::process::CommandExt, process::Command, time::UNIX_EPOCH};
    const PACKAGE: &[u8] = include_bytes!("../assets/VBCABLE_Driver_Pack46.zip");
    const NO_WINDOW: u32 = 0x0800_0000;

    // Always a new folder: the setup runs as administrator, so nothing else may be waiting in it.
    let now = UNIX_EPOCH.elapsed().unwrap_or_default().as_nanos();
    let folder = env::temp_dir().join(format!("micstrip-vb-cable-{now}"));
    fs::create_dir(&folder)?;
    fs::write(folder.join("package.zip"), PACKAGE)?;
    // Windows' own tar can read zip files. Another one in the search path may not.
    let tar = PathBuf::from(env::var_os("SystemRoot").unwrap_or("C:\\Windows".into())).join("System32\\tar.exe");
    let unpacked = Command::new(tar).args(["-xf", "package.zip"]).current_dir(&folder).creation_flags(NO_WINDOW).status()?;
    let setup = folder.join("VBCABLE_Setup_x64.exe");
    if unpacked.success() && setup.exists() { Ok(setup) } else { Err(io::Error::other("it can't be unpacked")) }
}

#[cfg(not(windows))]
pub fn unpack() -> io::Result<PathBuf> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Turns a sound device off, like "Don't allow" in the sound settings of Windows. That needs no
/// administrator.
#[cfg(windows)]
pub fn turn_off(id: &str) -> io::Result<()> {
    use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoIncrementMTAUsage};
    use windows::core::{GUID, HSTRING, PCWSTR};

    const POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    let id = HSTRING::from(id.trim_start_matches("wasapi:"));
    unsafe {
        CoIncrementMTAUsage()?; // COM works on every thread from here on
        let policy: policy::IPolicyConfig = CoCreateInstance(&POLICY_CONFIG, None, CLSCTX_ALL)?;
        Ok(policy.set_endpoint_visibility(PCWSTR(id.as_ptr()), false.into()).ok()?)
    }
}

#[cfg(not(windows))]
pub fn turn_off(_: &str) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// What Windows' own sound settings use. Microsoft doesn't document it, but it's the same since
/// Windows 7. Only the last entry is called, the others keep its place.
#[cfg(windows)]
#[allow(dead_code)]
mod policy {
    use windows::core::{BOOL, HRESULT, IUnknown, IUnknown_Vtbl, PCWSTR, interface};

    #[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
    pub unsafe trait IPolicyConfig: IUnknown {
        fn get_mix_format(&self);
        fn get_device_format(&self);
        fn reset_device_format(&self);
        fn set_device_format(&self);
        fn get_processing_period(&self);
        fn set_processing_period(&self);
        fn get_share_mode(&self);
        fn set_share_mode(&self);
        fn get_property_value(&self);
        fn set_property_value(&self);
        fn set_default_endpoint(&self);
        pub fn set_endpoint_visibility(&self, id: PCWSTR, visible: BOOL) -> HRESULT;
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::process::Command;

    /// Asks Windows for real, but about a device that doesn't exist.
    #[test]
    fn windows_understands_turning_a_device_off() {
        let answer = super::turn_off("wasapi:{0.0.0.00000000}.{00000000-0000-0000-0000-000000000000}");
        const NOT_FOUND: i32 = 0x8007_0490_u32 as i32;
        assert_eq!(answer.unwrap_err().raw_os_error(), Some(NOT_FOUND));
    }

    /// Windows itself checks the signatures, as it does before it installs a driver.
    #[test]
    fn the_package_unpacks_and_is_signed() {
        let setup = super::unpack().unwrap();
        let folder = setup.parent().unwrap();
        for (file, signer) in [("VBCABLE_Setup_x64.exe", "BUREL VINCENT"), ("vbaudio_cable64_win10.cat", "Microsoft Windows Hardware")] {
            let check =
                format!("$s = Get-AuthenticodeSignature '{}'; $s.Status; $s.SignerCertificate.Subject", folder.join(file).display());
            let answer = Command::new("powershell").args(["-NoProfile", "-Command", &check]).output().unwrap();
            let answer = String::from_utf8_lossy(&answer.stdout);
            assert!(answer.starts_with("Valid") && answer.contains(signer), "{file}: {answer}");
        }
        std::fs::remove_dir_all(folder).unwrap();
    }
}
