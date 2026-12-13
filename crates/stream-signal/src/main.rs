//! `stream-signal`: servidor de encontro do Stream.
//!
//! Uso: `stream-signal [--porta 47900]` (ou a variável de ambiente `PORT`, comum em
//! serviços de hospedagem). Escuta em todos os endereços (IPv4).

use std::sync::atomic::AtomicBool;

fn main() {
    let mut porta = std::env::var("PORT")
        .ok()
        .and_then(|p| p.parse::<u16>().ok())
        .unwrap_or(stream_signal::PORTA_PADRAO);
    let mut argumentos = std::env::args().skip(1);
    while let Some(argumento) = argumentos.next() {
        match argumento.as_str() {
            "--porta" | "--port" | "-p" => match argumentos.next().and_then(|p| p.parse().ok()) {
                Some(p) => porta = p,
                None => sair("depois de --porta vem um número (ex.: --porta 47900)"),
            },
            "--ajuda" | "--help" | "-h" => {
                println!(
                    "stream-signal: servidor de encontro do Stream\n\n\
                     Uso: stream-signal [--porta {}]\n\
                     Também lê a porta da variável de ambiente PORT.",
                    stream_signal::PORTA_PADRAO
                );
                return;
            }
            outro => sair(&format!("opção desconhecida: {outro} (use --ajuda)")),
        }
    }
    let ouvinte = match std::net::TcpListener::bind(("0.0.0.0", porta)) {
        Ok(o) => o,
        Err(e) => sair(&format!("não deu para abrir a porta {porta}: {e}")),
    };
    println!(
        "Servidor de encontro do Stream ouvindo na porta {porta} (ws://). \
         Ctrl+C para parar."
    );
    stream_signal::servir(ouvinte, &AtomicBool::new(false));
}

fn sair(motivo: &str) -> ! {
    eprintln!("stream-signal: {motivo}");
    std::process::exit(2);
}
