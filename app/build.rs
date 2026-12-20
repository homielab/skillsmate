//! Windows: puts the app icon in the .exe, for the taskbar and Explorer.

fn main() {
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../packaging/icons/skillsmate.ico");
        res.compile().expect("couldn't embed the Windows icon");
    }
}
