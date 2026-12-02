//! The serial ports the machine has, for the connection bar. Enumeration only: the scope
//! never opens a port (`t8l-link` does, and holds it exclusively).

/// The port names, sorted. An empty list means the machine has none.
///
/// # Errors
/// A sentence when the platform cannot list ports; that is not the same as having none.
#[cfg(not(target_arch = "wasm32"))]
pub fn list() -> Result<Vec<String>, String> {
    let mut names: Vec<String> = serialport::available_ports()
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|p| p.port_name)
        .collect();
    names.sort();
    Ok(names)
}

/// The browser cannot list serial ports; Web Serial asks the user to pick one (not wired
/// yet), so the list is empty by design here and the UI does not offer a port mode.
///
/// # Errors
/// Never.
#[cfg(target_arch = "wasm32")]
pub fn list() -> Result<Vec<String>, String> {
    Ok(Vec::new())
}
