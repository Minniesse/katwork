#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    use katwork_craft::startup::{bundle_if_present, serve_after_verify};
    use katwork_craft::verify::{BUNDLE_PATH, LIST_PATH, TrustedRoot};
    use std::path::Path;

    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("healthcheck") && args.len() == 1 {
        let addr = katwork_craft::health::API_ADDR
            .parse()
            .expect("a socket address");
        let healthy = katwork_craft::health::check(addr, std::time::Duration::from_secs(3));
        return std::process::ExitCode::from(u8::from(!healthy));
    }
    if std::env::args().nth(1).as_deref() != Some("serve") {
        eprintln!("usage: katwork-craft serve | healthcheck");
        return std::process::ExitCode::from(64);
    }
    let allow_local = std::env::var("KATWORK_CRAFT_ALLOW_LOCAL").as_deref() == Ok("1");
    let bundle = Path::new(BUNDLE_PATH);
    let code = serve_after_verify(
        Path::new("/"),
        Path::new(LIST_PATH),
        bundle_if_present(bundle),
        &TrustedRoot::embedded(),
        allow_local,
        &mut std::io::stderr(),
        || {
            eprintln!("katwork-craft: serve is not available yet");
            70
        },
    );
    std::process::ExitCode::from(code)
}

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("katwork-craft runs only on Linux");
    std::process::ExitCode::from(1)
}
