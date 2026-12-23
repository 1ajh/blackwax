fn main() {
    let config = slint_build::CompilerConfiguration::new().with_style("fluent-dark".into());
    slint_build::compile_with_config("ui/main.slint", config).expect("compiling the interface");
    println!("cargo:rerun-if-changed=ui/logo.ico");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let mut program = winresource::WindowsResource::new();
        program.set_icon("ui/logo.ico").set("ProductName", "Farfromthetree").set("FileDescription", "Farfromthetree");
        program.compile().expect("adding the program's icon");
    }
}
