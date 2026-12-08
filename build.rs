fn main() {
    println!("cargo:rerun-if-changed=assets/icono.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icono.ico");
        res.set("ProductName", "Galería");
        res.set("FileDescription", "Galería de fotos");
        res.compile().expect("no se pudo incrustar el icono (hace falta windres en el PATH)");
    }
}
