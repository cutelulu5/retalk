//! Embed a DPI-aware manifest, version and icon for the Windows executable.
//! Uses only the resource compiler shipped with the Windows SDK or MinGW.
use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    println!("cargo:rerun-if-changed=../../assets/icons/retalk.ico");
    println!("cargo:rerun-if-changed=../../packaging/windows/retalk.manifest");
    println!("cargo:rerun-if-env-changed=RC");
    println!("cargo:rerun-if-env-changed=RETALK_REQUIRE_RESOURCES");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let root = env::current_dir().unwrap().join("../..");
    let version = env!("CARGO_PKG_VERSION");
    let numeric = format!(
        "{},{},{},0",
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        env!("CARGO_PKG_VERSION_PATCH")
    );
    let rc = out.join("retalk.rc");
    fs::write(
        &rc,
        format!(
            r#"
101 ICON "assets/icons/retalk.ico"
1 24 "packaging/windows/retalk.manifest"
1 VERSIONINFO
FILEVERSION {numeric}
PRODUCTVERSION {numeric}
FILEOS 0x40004
FILETYPE 1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "FileDescription", "ReTalk\0"
      VALUE "FileVersion", "{version}\0"
      VALUE "OriginalFilename", "ReTalk.exe\0"
      VALUE "ProductName", "ReTalk\0"
      VALUE "ProductVersion", "{version}\0"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
        ),
    )
    .unwrap();
    let msvc = env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    let default = if msvc {
        "rc.exe"
    } else if cfg!(windows) {
        "windres"
    } else {
        "x86_64-w64-mingw32-windres"
    };
    let mut compiler = Command::new(env::var_os("RC").unwrap_or_else(|| default.into()));
    compiler.current_dir(root);
    let res = if msvc {
        let path = out.join("retalk.res");
        compiler.args(["/nologo", "/fo"]).arg(&path).arg(rc);
        path
    } else {
        let path = out.join("retalk.o");
        compiler
            .args(["-J", "rc", "-O", "coff", "-i"])
            .arg(rc)
            .arg("-o")
            .arg(&path);
        path
    };
    match compiler.status() {
        Ok(status) => assert!(status.success(), "Windows resource compilation failed"),
        Err(e)
            if e.kind() == std::io::ErrorKind::NotFound
                && env::var_os("RETALK_REQUIRE_RESOURCES").is_none() =>
        {
            println!("cargo:warning=Missing {default}, building without Windows resources");
            return;
        }
        Err(e) => panic!("Cannot start resource compiler {default}: {e}"),
    }
    if msvc {
        println!("cargo:rustc-link-arg-bin=retalk-app=/MANIFEST:NO");
    }
    println!("cargo:rustc-link-arg-bin=retalk-app={}", res.display());
}
