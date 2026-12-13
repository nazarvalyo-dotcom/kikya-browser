fn main() {
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../icon.ico");
        res.set("ProductName", "Kikya Browser");
        res.set("FileDescription", "Kikya Browser Setup");
        res.set("OriginalFilename", "KikyaBrowser-Setup.exe");
        if let Err(e) = res.compile() {
            println!("cargo:warning=winresource compile failed: {e}");
        }
    }
    println!("cargo:rerun-if-changed=../icon.ico");
}
