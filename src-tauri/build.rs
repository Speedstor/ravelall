fn main() {
    // Test settings for debug builds on a phone or tablet, which are not
    // started from a shell: lines of RAVELALL_NAME=value in dev-settings.env
    // (not in git) are compiled in. See `setting` in src/target.rs.
    println!("cargo:rerun-if-changed=dev-settings.env");
    if let Ok(text) = std::fs::read_to_string("dev-settings.env") {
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
