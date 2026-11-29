//! Puts the otherhand icon and the version into otherhand.exe (Windows builds only), so Explorer,
//! the taskbar and the Start menu show the logo. The icon comes from `assets/logo/otherhand.ico`
//! at the top of the repository. The resource compiler is `zig rc` (what the release script
//! uses), or `llvm-rc` / `windres` when those are on the path. With none of them the program
//! still builds, only without the icon, and a warning says so.
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../assets/logo/otherhand.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let ico = manifest.join("../../assets/logo/otherhand.ico").canonicalize().expect("assets/logo/otherhand.ico");
    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    let numbers: Vec<u16> = version.split(|c: char| !c.is_ascii_digit()).filter_map(|p| p.parse().ok()).chain([0, 0, 0, 0]).take(4).collect();
    let rc = out.join("otherhand.rc");
    let res = out.join("otherhand.res");
    let ico_path = ico.to_string_lossy().replace('\\', "/");
    std::fs::write(
        &rc,
        format!(
            "1 ICON \"{ico_path}\"\n\
             1 VERSIONINFO\n FILEVERSION {a},{b},{c},{d}\n PRODUCTVERSION {a},{b},{c},{d}\n\
             BEGIN\n BLOCK \"StringFileInfo\"\n BEGIN\n BLOCK \"040904b0\"\n BEGIN\n\
             VALUE \"ProductName\", \"otherhand\"\n VALUE \"FileDescription\", \"otherhand\"\n\
             VALUE \"CompanyName\", \"3E Labs\"\n VALUE \"LegalCopyright\", \"3E Studios LLC, MIT licence\"\n\
             VALUE \"FileVersion\", \"{version}\"\n VALUE \"OriginalFilename\", \"otherhand.exe\"\n\
             END\n END\n BLOCK \"VarFileInfo\"\n BEGIN\n VALUE \"Translation\", 0x0409, 1200\n END\n END\n",
            a = numbers[0], b = numbers[1], c = numbers[2], d = numbers[3]
        ),
    )
    .expect("write otherhand.rc");
    let attempts: [(&str, Vec<String>); 3] = [
        ("zig", vec!["rc".into(), rc.display().to_string(), res.display().to_string()]),
        ("llvm-rc", vec![format!("/FO{}", res.display()), rc.display().to_string()]),
        ("x86_64-w64-mingw32-windres", vec!["-i".into(), rc.display().to_string(), "-O".into(), "coff".into(), "-o".into(), res.display().to_string()]),
    ];
    for (prog, args) in attempts {
        if Command::new(prog).args(&args).status().map(|s| s.success()).unwrap_or(false) && res.exists() {
            println!("cargo:rustc-link-arg-bins={}", res.display());
            return;
        }
    }
    println!("cargo:warning=no resource compiler found (zig, llvm-rc, windres): otherhand.exe is built without its icon");
}
