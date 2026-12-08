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
    fs::copy("assets/app.manifest", out.join("app.manifest"))
        .expect("stage the application manifest");
    fs::write(
        out.join("app.rc"),
        "1 ICON \"microphone.ico\"\n1 24 \"app.manifest\"\n",
    )
    .expect("write the resource script");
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
