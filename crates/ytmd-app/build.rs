fn main() {
    println!("cargo:rerun-if-changed=../../assets/icons/ytmd.ico");
    #[cfg(windows)]
    {
        let mut res = winres::WindowsResource::new();
        res.set_icon("../../assets/icons/ytmd.ico");
        res.set("ProductName", "Youtube Music Desktop");
        res.set("FileDescription", "Youtube Music Desktop");
        res.set("InternalName", "Youtube Music Desktop");
        let _ = res.compile();
    }
}
