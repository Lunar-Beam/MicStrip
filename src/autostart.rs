//! Starting with Windows. Only the registry knows about it, so what MicStrip shows is always true.

use std::io;

/// Windows starts MicStrip with this if its window should stay in the tray.
pub const HIDDEN: &str = "--hidden";

#[cfg(windows)]
mod place {
    pub const NAME: &str = "MicStrip";
    #[cfg(not(test))]
    pub const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    /// Where the Task Manager notes what it switched off
    #[cfg(not(test))]
    pub const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
    #[cfg(test)]
    pub const RUN: &str = r"Software\MicStrip test\Run";
    #[cfg(test)]
    pub const APPROVED: &str = r"Software\MicStrip test\Approved";
}

#[cfg(windows)]
fn command(hidden: bool) -> io::Result<String> {
    let app = std::env::current_exe()?;
    Ok(if hidden { format!("\"{}\" {HIDDEN}", app.display()) } else { format!("\"{}\"", app.display()) })
}

/// `None` if Windows doesn't start this copy of MicStrip, otherwise whether it starts hidden.
#[cfg(windows)]
pub fn get() -> Option<bool> {
    use place::*;
    use windows_registry::CURRENT_USER;

    let run = CURRENT_USER.open(RUN).and_then(|key| key.get_string(NAME)).ok()?;
    let approved = CURRENT_USER.open(APPROVED).and_then(|key| key.get_value(NAME));
    if approved.is_ok_and(|value| value.first().is_some_and(|b| b % 2 == 1)) {
        return None;
    }
    [false, true].into_iter().find(|&hidden| command(hidden).is_ok_and(|c| c == run))
}

#[cfg(windows)]
pub fn set(start: Option<bool>) -> io::Result<()> {
    use place::*;
    use windows_registry::CURRENT_USER;

    let run = CURRENT_USER.create(RUN)?;
    let Some(hidden) = start else {
        return Ok(run.remove_value(NAME)?);
    };
    run.set_string(NAME, command(hidden)?)?;
    let _ = CURRENT_USER.create(APPROVED)?.remove_value(NAME); // usually isn't there
    Ok(())
}

#[cfg(not(windows))]
pub fn get() -> Option<bool> {
    None
}

#[cfg(not(windows))]
pub fn set(_: Option<bool>) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
