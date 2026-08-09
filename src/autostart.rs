use anyhow::{Context, Result, bail};

const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const NAME: &str = "RGBMusikHub";

#[cfg(windows)]
pub fn set(enabled: bool) -> Result<()> {
    let status = if enabled {
        let executable = std::env::current_exe().context("Programmpfad nicht verfügbar")?;
        let value = format!("\"{}\" --background", executable.display());
        std::process::Command::new("reg.exe")
            .args(["ADD", KEY, "/v", NAME, "/t", "REG_SZ", "/d", &value, "/f"])
            .status()?
    } else {
        std::process::Command::new("reg.exe")
            .args(["DELETE", KEY, "/v", NAME, "/f"])
            .status()?
    };
    if enabled && !status.success() {
        bail!("Windows-Autostart konnte nicht registriert werden");
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn set(_: bool) -> Result<()> {
    Ok(())
}
