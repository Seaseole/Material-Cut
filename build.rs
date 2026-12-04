//! Build script: embeds the application icon and Windows version metadata.
//!
//! Only runs for the `windows-gnu` target, where `windres` is available. On any
//! other target (or when `windres` is missing) the build continues normally and
//! the executable is produced without resources.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

const APP_NAME: &str = "Material Cut";
const APP_DESCRIPTION: &str = "Glass & Sheet Cutting Optimizer";
const APP_PUBLISHER: &str = "Material Cut";
const APP_COPYRIGHT: &str = "(c) 2026 Material Cut";

fn main() {
    println!("cargo:rerun-if-changed=assets/app.ico");
    println!("cargo:rerun-if-changed=assets/icon_64.rgba");
    println!("cargo:rerun-if-changed=build.rs");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("gnu") {
        println!(
            "cargo:warning=Skipping icon/version resources: only implemented for the GNU toolchain."
        );
        return;
    }

    let Some(windres) = find_windres() else {
        println!(
            "cargo:warning=windres.exe not found on PATH; building without icon/version resources."
        );
        return;
    };

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let ico = manifest_dir.join("assets").join("app.ico");
    if !ico.exists() {
        println!(
            "cargo:warning=assets/app.ico missing; run `cargo run --release --example make_icon`."
        );
        return;
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let rc_path = out_dir.join("material_cut.rc");
    let obj_path = out_dir.join("material_cut_rc.o");

    let version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into());
    let numeric = numeric_version(&version);

    let ico_rc = ico.to_string_lossy().replace('\\', "/");
    let rc = format!(
        r#"1 ICON "{ico}"

1 VERSIONINFO
FILEVERSION {numeric}
PRODUCTVERSION {numeric}
FILEOS 0x40004L
FILETYPE 0x1L
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "{publisher}\0"
      VALUE "FileDescription", "{app} - {desc}\0"
      VALUE "FileVersion", "{version}\0"
      VALUE "InternalName", "material-cut\0"
      VALUE "LegalCopyright", "{copyright}\0"
      VALUE "OriginalFilename", "material-cut.exe\0"
      VALUE "ProductName", "{app}\0"
      VALUE "ProductVersion", "{version}\0"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#,
        ico = ico_rc,
        numeric = numeric,
        publisher = APP_PUBLISHER,
        app = APP_NAME,
        desc = APP_DESCRIPTION,
        version = version,
        copyright = APP_COPYRIGHT,
    );

    if let Err(err) = fs::write(&rc_path, rc) {
        println!("cargo:warning=Failed to write resource script: {err}");
        return;
    }

    let output = Command::new(&windres)
        .arg("-O")
        .arg("coff")
        .arg("-i")
        .arg(&rc_path)
        .arg("-o")
        .arg(&obj_path)
        .output();

    match output {
        Ok(out) if out.status.success() => {
            println!("cargo:rustc-link-arg-bins={}", obj_path.display());
        }
        Ok(out) => {
            println!(
                "cargo:warning=windres failed; building without resources: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Err(err) => {
            println!("cargo:warning=Could not run windres ({err}); building without resources.");
        }
    }
}

/// `0.1.0` -> `0,1,0,0`; tolerates pre-release suffixes like `0.1.0-beta.2`.
fn numeric_version(version: &str) -> String {
    let mut parts: Vec<u16> = version
        .split(['.', '-', '+'])
        .take(4)
        .map(|p| {
            p.chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .parse::<u16>()
                .unwrap_or(0)
        })
        .collect();
    while parts.len() < 4 {
        parts.push(0);
    }
    parts
        .iter()
        .map(|p| p.to_string())
        .collect::<Vec<_>>()
        .join(",")
}

/// Locate `windres.exe`: on PATH first, then next to the C compiler.
fn find_windres() -> Option<PathBuf> {
    if let Ok(path) = env::var("WINDRES") {
        let candidate = PathBuf::from(path);
        if candidate.exists() {
            return Some(candidate);
        }
    }
    if let Some(found) = search_path("windres.exe") {
        return Some(found);
    }
    // Fall back to the toolchain bin dir (e.g. MinGW-w64 installed via winget).
    if let Ok(cc) = env::var("CC") {
        let cc = PathBuf::from(cc);
        if let Some(dir) = cc.parent() {
            let candidate = dir.join("windres.exe");
            if candidate.exists() {
                return Some(candidate);
            }
        }
    }
    None
}

fn search_path(exe: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    for dir in env::split_paths(&path) {
        let candidate = dir.join(exe);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}
