//! VB-CABLE, the virtual cable that brings the voice to other apps. Only signed drivers can add a
//! microphone to Windows. This one is by VB-Audio, and comes from their website:
//! https://vb-audio.com/Services/licensing.htm

use crate::download;
use std::{io, path::PathBuf};

/// The page that links to the newest package
const PAGE: &str = "https://vb-audio.com/Cable/";

/// Downloads VB-Audio's newest setup and gives the path of the program to start. That one runs as
/// administrator, so it has to have VB-Audio's signature.
pub fn fetch() -> io::Result<PathBuf> {
    let page = download::get(PAGE)?;
    let pack = newest(&String::from_utf8_lossy(&page)).ok_or_else(|| io::Error::other("It isn't on VB-Audio's website."))?;
    let address = format!("https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack{pack}.zip");
    let setup = download::unzip(&download::get(&address)?)?.join("VBCABLE_Setup_x64.exe");
    if signer(&setup)?.starts_with("CN=BUREL VINCENT") { Ok(setup) } else { Err(io::Error::other("It isn't signed by VB-Audio.")) }
}

/// The highest number of the packages that a page links to. It may link to old ones as well.
fn newest(page: &str) -> Option<u32> {
    page.split("/VBCABLE_Driver_Pack").skip(1).filter_map(|rest| rest.split(".zip").next()?.parse().ok()).max()
}

/// Who signed a program, or nothing if Windows doesn't accept the signature.
fn signer(program: &std::path::Path) -> io::Result<String> {
    const CHECK: &str =
        "$s = Get-AuthenticodeSignature -LiteralPath $env:PROGRAM; if ($s.Status -eq 'Valid') { $s.SignerCertificate.Subject }";
    let answer = download::tool("WindowsPowerShell\\v1.0\\powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", CHECK])
        .env("PROGRAM", program)
        .env_remove("PSModulePath") // from another version of PowerShell, it would break this one
        .output()?;
    Ok(String::from_utf8_lossy(&answer.stdout).trim().to_owned())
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
    /// Asks Windows for real, but about a device that doesn't exist.
    #[test]
    fn windows_understands_turning_a_device_off() {
        let answer = super::turn_off("wasapi:{0.0.0.00000000}.{00000000-0000-0000-0000-000000000000}");
        const NOT_FOUND: i32 = 0x8007_0490_u32 as i32;
        assert_eq!(answer.unwrap_err().raw_os_error(), Some(NOT_FOUND));
    }

    #[test]
    fn the_newest_package_is_found() {
        let page = r#"<a href="https://x/VBCABLE_Driver_Pack43.zip">old</a> <a href="https://x/VBCABLE_Driver_Pack112.zip">
            <a href="https://x/VBCABLE_Driver_Pack46.zip"> <a href="https://x/VBCable_MACDriver_Pack900.zip"> /VBCABLE_Driver_Packs"#;
        assert_eq!(super::newest(page), Some(112));
        assert_eq!(super::newest("moved"), None);
    }

    #[test]
    fn only_a_valid_signature_counts() {
        let windows = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        assert!(super::signer(&windows.join("explorer.exe")).unwrap().contains("O=Microsoft Corporation"));
        assert_eq!(super::signer(&std::env::current_exe().unwrap()).unwrap(), "");
    }

    /// Asks VB-Audio, but doesn't start the setup: `cargo test online -- --ignored`
    #[test]
    #[ignore]
    fn online_the_setup_can_be_fetched() {
        let setup = super::fetch().unwrap();
        println!("{}", setup.display());
        std::fs::remove_dir_all(setup.parent().unwrap()).unwrap();
    }
}
