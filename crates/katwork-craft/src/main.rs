#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    eprintln!("katwork-craft: serve is not available yet");
    std::process::ExitCode::from(70)
}

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("katwork-craft runs only on Linux");
    std::process::ExitCode::from(1)
}
