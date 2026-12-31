fn main() {
    let target = std::env::var("TARGET").unwrap_or_default();
    if target.contains("windows-msvc") {
        println!("cargo:rustc-link-arg=/DELAYLOAD:mfplat.dll");
        println!("cargo:rustc-link-arg=/IGNORE:4199");
        println!("cargo:rustc-link-lib=delayimp");
    }
    let mic = "src/host/mic";
    match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("macos") => {
            let output = "src/host/audio/output.c";
            println!("cargo:rerun-if-changed={output}");
            cc::Build::new().file(output).compile("airhand_output");
            println!("cargo:rerun-if-changed={mic}/pcm.h");
            println!("cargo:rerun-if-changed={mic}/tap.m");
            cc::Build::new()
                .std("gnu11")
                .flag("-fobjc-arc")
                .flag("-fblocks")
                .file(format!("{mic}/tap.m"))
                .compile("airhand_mic");
            let vd = "src/host/virtual_display/mac.m";
            println!("cargo:rerun-if-changed={vd}");
            cc::Build::new()
                .std("gnu11")
                .flag("-fobjc-arc")
                .flag("-fblocks")
                .file(vd)
                .compile("airhand_vd");
            let annotation = "src/host/annotation/macos.m";
            println!("cargo:rerun-if-changed={annotation}");
            let curtain = "src/host/virtual_display/curtain.m";
            println!("cargo:rerun-if-changed={curtain}");
            cc::Build::new()
                .std("gnu11")
                .flag("-fobjc-arc")
                .flag("-fblocks")
                .file(curtain)
                .file(annotation)
                .compile("airhand_curtain");
            for src in ["src/host/input/force_quit.m", "src/host/encoder/riv/snapshot.m", "src/hotkeys.m"] {
                println!("cargo:rerun-if-changed={src}");
            }
            println!("cargo:rustc-link-lib=framework=Carbon");
            println!("cargo:rustc-link-lib=framework=ApplicationServices");
            let video = "src/metal/player.m";
            println!("cargo:rerun-if-changed={video}");
            cc::Build::new()
                .std("gnu11")
                .flag("-fobjc-arc")
                .flag("-fblocks")
                .file(video)
                .file("src/host/input/force_quit.m")
                .file("src/host/encoder/riv/snapshot.m")
                .file("src/hotkeys.m")
                .compile("airhand_metal");
            awdl_helper();
            for framework in [
                "AppKit",
                "AVFAudio",
                "CoreAudio",
                "CoreGraphics",
                "CoreMedia",
                "CoreVideo",
                "Foundation",
                "Metal",
                "MetalPerformanceShaders",
                "QuartzCore",
                "VideoToolbox",
            ] {
                println!("cargo:rustc-link-lib=framework={framework}");
            }
        }
        Ok("linux") => {
            println!("cargo:rerun-if-changed={mic}/pcm.h");
            println!("cargo:rerun-if-changed={mic}/pipewire.c");
            let pw = pkg_config::Config::new()
                .cargo_metadata(false)
                .atleast_version("0.3.49")
                .probe("libpipewire-0.3")
                .expect("install libpipewire-0.3-dev to build the virtual microphone");
            cc::Build::new()
                .std("gnu11")
                .includes(pw.include_paths)
                .file(format!("{mic}/pipewire.c"))
                .compile("airhand_mic");
            for path in pw.link_paths {
                println!("cargo:rustc-link-search=native={}", path.display());
            }
            for lib in pw.libs {
                println!("cargo:rustc-link-lib={lib}");
            }
        }
        _ => {}
    }
    if target.contains("windows") {
        // Tauri 的默认图标是 32512。远控图标排在它后面，避免替换主程序图标。
        println!("cargo:rerun-if-changed=icons/remote-window.ico");
        let windows = tauri_build::WindowsAttributes::new().append_rc_content(
            r#"32513 ICON "icons/remote-window.ico"
STRINGTABLE
BEGIN
    32514 "Airhand Plus Remote"
END"#,
        );
        tauri_build::try_build(tauri_build::Attributes::new().windows_attributes(windows))
            .expect("build Windows resources");
    } else {
        tauri_build::build();
    }
}

fn awdl_helper() {
    let src = "src/awdl/helper.c";
    println!("cargo:rerun-if-changed={src}");
    println!("cargo:rerun-if-env-changed=AIRHAND_APPLE_TEAM_ID");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"))
        .join("airhand-plus-awdl");
    let compiler = cc::Build::new()
        .std("gnu11")
        .opt_level(2)
        .debug(false)
        .warnings(true)
        .get_compiler();
    let mut cmd = compiler.to_command();
    cmd.arg(src).arg("-o").arg(&out);
    if let Ok(team) = std::env::var("AIRHAND_APPLE_TEAM_ID")
        && !team.is_empty()
        && team.chars().all(|c| c.is_ascii_alphanumeric())
    {
        cmd.arg(format!("-DAIRHAND_APPLE_TEAM_ID=\"{team}\""));
    }
    let status = cmd
        .args([
            "-framework",
            "Security",
            "-framework",
            "CoreFoundation",
            "-Wl,-dead_strip",
            "-Wl,-S",
            "-Wl,-x",
        ])
        .status()
        .expect("run the C compiler for the AWDL helper");
    assert!(status.success(), "compiling {src} failed");
}
