//! Testa a captura e a caixa de som juntas, sem rede: o som capturado (do PC inteiro, ou do
//! aplicativo com o pid dado) passa pelo Opus e toca de volta com a sincronia de quem assiste.
//!
//! `cargo run -p stream-audio --example eco [pid]`
//!
//! Use fones: sem eles, o som que sai da caixa volta para a captura do PC inteiro.

use std::sync::Arc;
use std::time::{Duration, Instant};

use stream_audio::{CapturaDeSom, FonteDeSom, Reprodutor};

fn main() {
    let fonte = match std::env::args().nth(1).and_then(|a| a.parse().ok()) {
        Some(pid) => FonteDeSom::Aplicativo { pid },
        None => FonteDeSom::PcInteiro,
    };
    let reprodutor = Arc::new(Reprodutor::novo());
    let r = Arc::clone(&reprodutor);
    let captura = CapturaDeSom::iniciar(
        fonte,
        Box::new(move |p| r.som_chegou(&p.dados, p.tempo_100ns, Instant::now())),
    )
    .expect("captura de som");
    for _ in 0..10 {
        std::thread::sleep(Duration::from_millis(500));
        let c = captura.estado();
        let t = reprodutor.estado();
        println!(
            "captura: {} nível {:.2} pacotes {} erro {:?} · caixa: recebendo {} nível {:.2} \
             espera {:?} erro {:?}",
            c.descricao, c.nivel, c.pacotes, c.erro, t.recebendo, t.nivel, t.atraso_ms, t.erro
        );
    }
}
