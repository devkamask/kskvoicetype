use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    println!("cargo:rerun-if-changed=assets/microphone.ico");
    println!("cargo:rerun-if-changed=assets/app.manifest");
    println!("cargo:rerun-if-env-changed=RC");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::copy("assets/microphone.ico", out.join("microphone.ico"))
        .expect("stage the microphone ICO");
    let major = env!("CARGO_PKG_VERSION_MAJOR");
    let minor = env!("CARGO_PKG_VERSION_MINOR");
    let patch = env!("CARGO_PKG_VERSION_PATCH");
    let version = env!("CARGO_PKG_VERSION");
    let manifest = fs::read_to_string("assets/app.manifest")
        .expect("read the application manifest")
        .replace("@VERSION@", &format!("{major}.{minor}.{patch}.0"));
    fs::write(out.join("app.manifest"), manifest).expect("stage the application manifest");
    fs::write(
        out.join("app.rc"),
        format!(
            r#"1 ICON "microphone.ico"
1 24 "app.manifest"
1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEOS 0x40004L
FILETYPE 0x1L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904B0"
        BEGIN
            VALUE "FileDescription", "KskVoiceType"
            VALUE "FileVersion", "{version}"
            VALUE "ProductName", "KskVoiceType"
            VALUE "ProductVersion", "{version}"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0409, 1200
    END
END
"#
        ),
    )
    .expect("write the application resources");
    let resource = out.join("app.res");
    let status = Command::new(resource_compiler())
        .current_dir(&out)
        .args(["/nologo", "/fo", "app.res", "app.rc"])
        .status()
        .expect("start rc.exe from the Windows SDK (or set RC)");
    assert!(status.success(), "failed to compile the application icon");
    println!(
        "cargo:rustc-link-arg-bin=kskvoicetype={}",
        resource.display()
    );
    println!("cargo:rustc-link-arg-bin=kskvoicetype=/MANIFEST:NO");
}

fn resource_compiler() -> PathBuf {
    if let Some(rc) = env::var_os("RC") {
        return rc.into();
    }
    if let Some(path) = env::var_os("ProgramFiles(x86)") {
        let bin = Path::new(&path).join("Windows Kits/10/bin");
        if let Some(rc) = fs::read_dir(bin)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path().join("x64/rc.exe"))
            .filter(|file| file.is_file())
            .max()
        {
            return rc;
        }
    }
    "rc.exe".into()
}
