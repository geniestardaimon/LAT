use std::path::PathBuf;

pub fn home_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn data_dir() -> PathBuf {
    let home = home_dir();
    let current = home.join(".lat");
    for legacy_name in [".laost", ".ldost"] {
        let legacy = home.join(legacy_name);
        if !current.exists() && legacy.is_dir() {
            let _ = std::fs::rename(&legacy, &current);
        }
    }
    current
}
