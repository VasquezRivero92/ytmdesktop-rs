fn main() {
    println!("cargo:rerun-if-changed=../assets/icons/ytmd.ico");
    println!("cargo:rerun-if-changed=../target/release/ytmdesktop.exe");
    #[cfg(windows)]
    {
        let mut res = winres::WindowsResource::new();
        res.set_icon("../assets/icons/ytmd.ico");
        res.set("ProductName", "Youtube Music Desktop Installer");
        res.set("FileDescription", "Instalador de Youtube Music Desktop");
        res.set("InternalName", "YoutubeMusicDesktop-Setup");
        let _ = res.compile();
    }
}
