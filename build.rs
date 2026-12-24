fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    let mut r = winresource::WindowsResource::new();
    r.set_icon("assets/icon.ico").set("ProductName", "PW Monitor").set("FileDescription", "PW Monitor");
    r.compile().expect("falha ao embutir ícone e versão");
}
