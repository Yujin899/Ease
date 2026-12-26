fn main() {
    println!("cargo:rerun-if-changed=res");
    let mut r = winresource::WindowsResource::new();
    r.set_icon("res/ease.ico")
        .set("ProductName", "Ease")
        .set("FileDescription", "Ease — Smooth-compatible window framing companion");
    if let Err(e) = r.compile() {
        println!("cargo:warning=failed to embed icon: {e}");
    }
}
