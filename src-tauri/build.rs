fn main() {
    // Test settings for debug builds on the iPad simulator, which are not
    // started from a shell: lines of RAVELALL_NAME=value in dev-settings.env
    // (not in git) are compiled in. See `setting` in src/target.rs.
    // Only for those builds: cargo also hands these to `cargo run` and
    // `cargo test`, where they would pass for the real environment.
    println!("cargo:rerun-if-changed=dev-settings.env");
    // And only for the simulator: a build for a real iPad must not carry the
    // address of a test server on the Mac.
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let abi = std::env::var("CARGO_CFG_TARGET_ABI").unwrap_or_default();
    let simulator = os == "ios" && abi == "sim";
    if let Some(text) = std::fs::read_to_string("dev-settings.env").ok().filter(|_| simulator) {
        for line in text.lines() {
            if let Some((name, value)) = line.trim().split_once('=') {
                if name.starts_with("RAVELALL_") {
                    println!("cargo:rustc-env={name}={value}");
                }
            }
        }
    }
    tauri_build::build()
}
