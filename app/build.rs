fn main() {
    slint_build::compile("ui/app.slint").unwrap();
    // The icon and version that Windows shows for the file. Only made when building on Windows.
    #[cfg(windows)]
    winresource::WindowsResource::new().set_icon("ui/icon.ico").set("ProductName", "Say It Down").set("FileDescription", "Say It Down").compile().unwrap();
}
