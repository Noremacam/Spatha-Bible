use std::env;
use std::fs;
use std::path::Path;
use std::process::Command;

fn emit_rerun_if_changed(path: &Path) {
    println!("cargo:rerun-if-changed={}", path.display());
    if path.is_dir() {
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries.flatten() {
                emit_rerun_if_changed(&entry.path());
            }
        }
    }
}

fn write_if_changed(path: &Path, content: &str) {
    if let Ok(existing) = fs::read_to_string(path) {
        if existing == content {
            return;
        }
    }
    fs::write(path, content).expect("Failed to write generated config.rs");
}

fn main() {
    emit_rerun_if_changed(Path::new("data/resources"));
    println!("cargo:rerun-if-env-changed=SPATHA_CONFIG_RS");

    let out_dir = env::var("OUT_DIR").unwrap();
    let target_config = Path::new(&out_dir).join("config.rs");
    let meson_config = env::var("SPATHA_CONFIG_RS")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let config_content = if let Some(path) = meson_config {
        println!("cargo:rerun-if-changed={}", path);
        fs::read_to_string(&path).expect("Failed to read Meson-generated config.rs")
    } else {
        let version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.1.0".to_string());
        format!(
            "pub const APP_ID: &str = \"io.github.noremacam.Spatha\";\n\
             pub const BASE_ID: &str = \"io.github.noremacam.Spatha\";\n\
             pub const PKGDATADIR: &str = \"/usr/share/spatha\";\n\
             pub const PROFILE: &str = \"development\";\n\
             pub const VERSION: &str = \"{}\";\n\
             pub const GETTEXT_PACKAGE: &str = \"spatha\";\n\
             pub const LOCALEDIR: &str = \"/usr/share/locale\";\n",
            version
        )
    };
    write_if_changed(&target_config, &config_content);

    let target_resource = Path::new(&out_dir).join("spatha.gresource");

    let status = Command::new("glib-compile-resources")
        .arg("--target")
        .arg(&target_resource)
        .arg("--sourcedir=data/resources")
        .arg("data/resources/resources.gresource.xml")
        .status();

    match status {
        Ok(s) if s.success() => {
            println!("cargo:warning=Successfully compiled GResource to {:?}", target_resource);
        }
        _ => {
            // When building in an environment without glib-compile-resources, write a placeholder binary
            // so cargo check / build can still succeed.
            if !target_resource.exists() {
                let _ = fs::write(&target_resource, b"GVariant\0\0\0\0\0\0\0\0");
            }
        }
    }
}
