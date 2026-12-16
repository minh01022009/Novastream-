fn main() {
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/novastream.ico");
        res.set("ProductName", "Novastream");
        res.set("FileDescription", "Novastream USB Second Display Host");
        if let Err(e) = res.compile() {
            println!("cargo:warning=Failed to embed Windows icon resource: {e}");
        }
    }
}
