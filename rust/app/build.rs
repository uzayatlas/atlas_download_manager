//! Puts the icons of `ui/icons` in the exe (`icons.rs` in `OUT_DIR`, read by `ui::icon`), and in
//! the Windows build its own icon, its version and `windows/app.manifest`: a double click opens
//! no console window.

use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let root = PathBuf::from(var("CARGO_MANIFEST_DIR"));
    let out = PathBuf::from(var("OUT_DIR"));
    icons(&root.join("ui/icons"), &out);
    if var("CARGO_CFG_TARGET_OS") == "windows" && var("CARGO_CFG_TARGET_ENV") == "msvc" {
        windows_resources(&root, &out);
    }
}

fn var(key: &str) -> String {
    std::env::var(key).unwrap_or_default()
}

/// `ICONS`: name and content of each svg file, sorted by name.
fn icons(folder: &Path, out: &Path) {
    println!("cargo:rerun-if-changed={}", folder.display());
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder)
        .expect("reading ui/icons")
        .map(|file| file.expect("reading ui/icons").path())
        .filter(|path| path.extension().is_some_and(|e| e == "svg"))
        .collect();
    files.sort_by_key(|path| path.file_stem().map(ToOwned::to_owned));
    let mut code = String::from("static ICONS: &[(&str, &[u8])] = &[\n");
    for path in files {
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        let file = path.to_string_lossy();
        code += &format!("    ({name:?}, include_bytes!({file:?})),\n");
    }
    code += "];\n";
    std::fs::write(out.join("icons.rs"), code).expect("writing icons.rs");
}

fn windows_resources(root: &Path, out: &Path) {
    let manifest = root.join("windows").join("app.manifest");
    println!("cargo:rerun-if-changed={}", manifest.display());
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!(
        "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
        manifest.display()
    );

    let icon = root.join("windows").join("icon.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    let icon = icon.display().to_string().replace('\\', "/");
    let version = var("CARGO_PKG_VERSION");
    let numbers = ["MAJOR", "MINOR", "PATCH"]
        .map(|part| var(&format!("CARGO_PKG_VERSION_{part}")))
        .join(",");
    let script = format!(
        r#"#pragma code_page(65001)
1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {numbers},0
PRODUCTVERSION {numbers},0
FILEOS 0x40004
FILETYPE 1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "CompanyName", "Atlas Download Manager"
      VALUE "FileDescription", "Atlas Download Manager"
      VALUE "FileVersion", "{version}"
      VALUE "LegalCopyright", "© 2026-present Atlas Download Manager. GPL-3.0-or-later."
      VALUE "OriginalFilename", "AtlasDownloadManager.exe"
      VALUE "ProductName", "Atlas Download Manager"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    );
    let file = out.join("app.rc");
    std::fs::write(&file, script).expect("writing app.rc");
    embed_resource::compile(&file, embed_resource::NONE)
        .manifest_required()
        .expect("compiling the Windows resources");
}
