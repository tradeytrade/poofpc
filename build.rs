//! Embeds the icon and version information in the executable.

fn main() {
    println!("cargo::rerun-if-changed=assets/poofpc.ico");
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon("assets/poofpc.ico")
        .set("ProductName", "PoofPC")
        .set("FileDescription", "PoofPC")
        .set("LegalCopyright", "MIT License");
    resource.compile().expect("embed the Windows resources");
}
