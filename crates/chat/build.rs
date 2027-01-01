use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=native/macos_av.m");
    println!("cargo:rerun-if-changed=native/macos_screen.m");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();

    if target_os == "macos" && target_arch != "wasm32" {
        let clang_arch = match target_arch.as_str() {
            "x86_64" => "x86_64",
            "aarch64" => "arm64",
            other => panic!("unsupported macOS target architecture: {other}"),
        };
        let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
        let av_obj = out_dir.join("macos_av.o");
        let screen_obj = out_dir.join("macos_screen.o");
        let lib_path = out_dir.join("libstreuen_macos_av.a");

        for (src, obj) in [
            ("native/macos_av.m", &av_obj),
            ("native/macos_screen.m", &screen_obj),
        ] {
            let status = Command::new("clang")
                .args([
                    "-arch",
                    clang_arch,
                    "-c",
                    "-fobjc-arc",
                    "-O2",
                    "-Wall",
                    "-Wextra",
                    src,
                    "-o",
                ])
                .arg(obj)
                .status()
                .unwrap_or_else(|e| panic!("failed to invoke clang to compile {src}: {e}"));
            assert!(status.success(), "clang failed to compile {src}");
        }

        let ar_status = Command::new("ar")
            .args(["rcs"])
            .arg(&lib_path)
            .arg(&av_obj)
            .arg(&screen_obj)
            .status()
            .expect("failed to invoke ar to archive libstreuen_macos_av.a");
        assert!(ar_status.success(), "ar failed to create libstreuen_macos_av.a");

        println!("cargo:rustc-link-search=native={}", out_dir.display());
        println!("cargo:rustc-link-lib=static=streuen_macos_av");
        println!("cargo:rustc-link-lib=framework=AVFoundation");
        println!("cargo:rustc-link-lib=framework=CoreGraphics");
        println!("cargo:rustc-link-lib=framework=CoreMedia");
        println!("cargo:rustc-link-lib=framework=CoreVideo");
        println!("cargo:rustc-link-lib=framework=Foundation");
        println!("cargo:rustc-link-lib=framework=ScreenCaptureKit");
    }
}
