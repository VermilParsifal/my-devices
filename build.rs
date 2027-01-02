#[path = "src/icon.rs"]
mod icon;

fn main() {
    println!("cargo:rerun-if-changed=src/taskbar.cpp");
    println!("cargo:rustc-link-lib=dwmapi");
    println!("cargo:rustc-link-lib=advapi32");
    cc::Build::new().cpp(true).file("src/taskbar.cpp").flag("/std:c++17").flag("/EHsc").compile("taskbar");
    println!("cargo:rerun-if-changed=src/kiyo.cpp");
    println!("cargo:rerun-if-changed=src/kiyo_h264.h");
    println!("cargo:rerun-if-changed=src/kiyo_shared.h");
    println!("cargo:rerun-if-changed=camera/common.h");
    println!("cargo:rerun-if-changed=camera/output.h");
    println!("cargo:rerun-if-changed=camera/effects.h");
    println!("cargo:rerun-if-changed=camera/detail_avx2.h");
    println!("cargo:rerun-if-changed=camera/compare.h");
    println!("cargo:rerun-if-changed=src/kiyo_port.cpp");
    println!("cargo:rerun-if-changed=camera/binding.h");
    println!("cargo:rerun-if-changed=src/kiyo_cover.cpp");
    println!("cargo:rerun-if-changed=camera/ai/status.h");
    println!("cargo:rerun-if-changed=camera/cover.h");
    println!("cargo:rerun-if-changed=camera/ai/config.h");
    cc::Build::new()
        .cpp(true)
        .file("src/kiyo.cpp")
        .file("src/kiyo_cover.cpp")
        .file("src/kiyo_port.cpp")
        .flag("/std:c++17")
        .flag("/EHsc")
        .compile("kiyo");
    for lib in [
        "cfgmgr32",
        "shell32",
        "uuid",
        "windowscodecs",
        "comdlg32",
        "strmiids",
        "ole32",
        "oleaut32",
        "ksuser",
        "mfsensorgroup",
        "mfplat",
        "mf",
        "mfreadwrite",
        "mfuuid",
        "wmcodecdspuuid",
    ] {
        println!("cargo:rustc-link-lib={lib}");
    }
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=src/icon.rs");
    println!("cargo:rerun-if-changed=mic-tray/mic_tray_helper.cpp");
    println!("cargo:rerun-if-changed=target/mic-tray/MicTrayHelper.dll");
    println!("cargo:rerun-if-changed=target/mic-tray/MicTrayHelper.version");
    let mic_tray_ver = std::fs::read_to_string("target/mic-tray/MicTrayHelper.version")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_owned());
    println!("cargo:rustc-env=MIC_TRAY_VERSION={mic_tray_ver}");
    println!("cargo:rerun-if-changed=xaml-styler/shell_styler_tap.cpp");
    println!("cargo:rerun-if-changed=target/xaml-styler/ShellStylerTAP.dll");
    println!("cargo:rerun-if-changed=target/xaml-styler/ShellStylerTAP.version");
    let xaml_styler_ver = std::fs::read_to_string("target/xaml-styler/ShellStylerTAP.version")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_owned());
    println!("cargo:rustc-env=XAML_STYLER_VERSION={xaml_styler_ver}");

    let icon_path = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("sun.ico");
    let size = 32_u32;
    let pixels = icon::sun_rgba(size);
    let mask_bytes = 4 * size;
    let image_bytes = 40 + size * size * 4 + mask_bytes;
    let mut ico = vec![0, 0, 1, 0, 1, 0, size as u8, size as u8, 0, 0, 1, 0, 32, 0];
    for value in [image_bytes, 22, 40, size, size * 2] {
        ico.extend(value.to_le_bytes());
    }
    ico.extend([1, 0, 32, 0]);
    ico.extend([0; 24]);
    for row in pixels.chunks_exact(size as usize * 4).rev() {
        for pixel in row.chunks_exact(4) {
            ico.extend([pixel[2], pixel[1], pixel[0], pixel[3]]);
        }
    }
    ico.resize(22 + image_bytes as usize, 0);
    std::fs::write(&icon_path, ico).expect("write application icon");

    winresource::WindowsResource::new()
        .set_icon(icon_path.to_str().unwrap())
        .set_manifest_file("app.manifest")
        .set("ProductName", "my-devices")
        .set("FileDescription", "my-devices")
        .compile()
        .expect("compile Windows application resources");
}
