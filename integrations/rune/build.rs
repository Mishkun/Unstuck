use std::{env, path::PathBuf, process::Command};

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let sources = [
        "Core.swift",
        "ProcessRunner.swift",
        "StatusItem.swift",
        "ImagePicker.swift",
        "AttachmentPreview.swift",
    ];
    let directory = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../menubar");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").unwrap().as_str() {
        "aarch64" => "arm64",
        "x86_64" => "x86_64",
        other => panic!("unsupported macOS architecture: {other}"),
    };
    println!("cargo:rerun-if-env-changed=MACOSX_DEPLOYMENT_TARGET");
    let deployment = env::var("MACOSX_DEPLOYMENT_TARGET").unwrap_or_else(|_| "11.0".into());
    let mut swift = Command::new("xcrun");
    swift.args([
        "swiftc",
        "-swift-version",
        "5",
        "-parse-as-library",
        "-emit-library",
        "-static",
        "-module-name",
        "AsyncInboxStatus",
        "-target",
        &format!("{arch}-apple-macosx{deployment}"),
    ]);
    for source in sources {
        let path = directory.join(source);
        println!("cargo:rerun-if-changed={}", path.display());
        swift.arg(path);
    }
    let status = swift
        .arg("-o")
        .arg(out.join("libAsyncInboxStatus.a"))
        .status()
        .expect("Xcode command line tools (swiftc) are required");
    assert!(status.success(), "Swift status item compilation failed");
    let compiler = Command::new("xcrun")
        .args(["--find", "swiftc"])
        .output()
        .unwrap();
    assert!(compiler.status.success(), "could not locate Swift runtime");
    let compiler = PathBuf::from(String::from_utf8(compiler.stdout).unwrap().trim());
    let runtime = compiler
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("lib/swift/macosx");
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-search=native={}", runtime.display());
    println!("cargo:rustc-link-search=native=/usr/lib/swift");
    println!("cargo:rustc-link-lib=static=AsyncInboxStatus");
    println!("cargo:rustc-link-lib=framework=AppKit");
    println!("cargo:rustc-link-lib=framework=Quartz");
    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
}
