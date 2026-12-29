//! `stream-signal`: servidor de encontro do Stream.
//!
//! Uso: `stream-signal [--porta 47900] [--por-endereco 32]` (ou a variável de ambiente `PORT`, comum em
//! serviços de hospedagem). Escuta em todos os endereços (IPv4).

use std::sync::atomic::AtomicBool;

fn main() {
    let mut porta = std::env::var("PORT")
        .ok()
        .and_then(|p| p.parse::<u16>().ok())
        .unwrap_or(stream_signal::PORTA_PADRAO);
    let mut limites = stream_signal::Limites::default();
    let mut argumentos = std::env::args().skip(1);
    while let Some(argumento) = argumentos.next() {
        match argumento.as_str() {
            "--porta" | "--port" | "-p" => match argumentos.next().and_then(|p| p.parse().ok()) {
                Some(p) => porta = p,
                None => sair("depois de --porta vem um número (ex.: --porta 47900)"),
            },
            "--por-endereco" => match argumentos.next().and_then(|n| n.parse().ok()) {
                Some(n) => limites.por_endereco = n,
                None => sair("depois de --por-endereco vem um número (0 = sem limite)"),
            },
            "--ajuda" | "--help" | "-h" => {
                println!(
                    "stream-signal: servidor de encontro do Stream\n\n\
                     Uso: stream-signal [--porta {}] [--por-endereco {}]\n\
                     --por-endereco: conexões ao mesmo tempo de um endereço da internet\n\
                     (0 = sem limite; a rede local não conta).\n\
                     Também lê a porta da variável de ambiente PORT.",
                    stream_signal::PORTA_PADRAO,
                    stream_signal::MAX_POR_ENDERECO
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
    stream_signal::servir_com(ouvinte, &AtomicBool::new(false), limites);
}

fn sair(motivo: &str) -> ! {
    eprintln!("stream-signal: {motivo}");
    std::process::exit(2);
}
