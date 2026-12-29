//! Põe o ícone dentro do `stream.exe`: é o que aparece no Explorador, nos atalhos e na barra de
//! tarefas com o app fixado e fechado.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=icones/stream.ico");
    // Só num Windows há o compilador de recursos (ao conferir o alvo Windows num Linux, não).
    #[cfg(windows)]
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        winresource::WindowsResource::new()
            .set_icon("icones/stream.ico")
            .compile()
            .expect("não deu para pôr o ícone no stream.exe");
    }
}
