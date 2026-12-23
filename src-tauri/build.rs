fn main() {
    // Cargo sets the package directory as cwd. Invoke PowerShell directly to
    // avoid nested shell expansion by the frontend build hook.
    #[cfg(all(windows, feature = "directml"))]
    if std::env::var("PROFILE").as_deref() == Ok("release") {
        let script = std::path::Path::new("../scripts/stage-directml.ps1");
        println!("cargo:rerun-if-changed={}", script.display());
        let status = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-File"])
            .arg(script)
            .status()
            .expect("PowerShell is required to stage DirectML");
        assert!(status.success(), "DirectML staging failed");
        for name in ["onnxruntime.dll", "DirectML.dll"] {
            let path = std::path::Path::new("gpu-runtime").join(name);
            println!("cargo:rerun-if-changed={}", path.display());
            let bytes = std::fs::metadata(&path).expect("Missing runtime DLL").len();
            assert!(bytes > 1_000_000, "Incomplete runtime DLL: {name}");
            println!("cargo:warning=Staged {name} ({bytes} bytes)");
        }
    }
    tauri_build::build()
}
