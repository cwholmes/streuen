use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=native/macos_av.m");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();

    if target_os == "macos" && target_arch != "wasm32" {
        let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
        let obj_path = out_dir.join("macos_av.o");
        let lib_path = out_dir.join("libstreuen_macos_av.a");

        let status = Command::new("clang")
            .args([
                "-c",
                "-fobjc-arc",
                "-O2",
                "-Wall",
                "-Wextra",
                "native/macos_av.m",
                "-o",
            ])
            .arg(&obj_path)
            .status()
            .expect("failed to invoke clang to compile native/macos_av.m");
        assert!(status.success(), "clang failed to compile native/macos_av.m");

        let ar_status = Command::new("ar")
            .args(["rcs"])
            .arg(&lib_path)
            .arg(&obj_path)
            .status()
            .expect("failed to invoke ar to archive libstreuen_macos_av.a");
        assert!(ar_status.success(), "ar failed to create libstreuen_macos_av.a");

        println!("cargo:rustc-link-search=native={}", out_dir.display());
        println!("cargo:rustc-link-lib=static=streuen_macos_av");
        println!("cargo:rustc-link-lib=framework=AVFoundation");
        println!("cargo:rustc-link-lib=framework=CoreMedia");
        println!("cargo:rustc-link-lib=framework=CoreVideo");
        println!("cargo:rustc-link-lib=framework=Foundation");
    }
}
