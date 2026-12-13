//! Testa a captura de som sem interface.
//!
//! `cargo run -p stream-audio --example som [pid]`
//!
//! Lista os aplicativos com som, captura 5 s do PC inteiro e 5 s de um aplicativo (o pid dado ou o
//! primeiro que estiver tocando) mostrando o estado a cada 0,5 s, e depois abre e fecha capturas
//! seguidas, como na troca de fonte da tela de transmitir. Deixe algum som tocando.

use std::time::{Duration, Instant};

use stream_audio::{CapturaDeSom, FonteDeSom, listar_aplicativos};

fn acompanhar(fonte: FonteDeSom, segundos: u64) {
    println!("--- {fonte:?} por {segundos} s");
    let captura = match CapturaDeSom::iniciar(fonte, Box::new(|_| {})) {
        Ok(c) => c,
        Err(e) => {
            println!("não começou: {e}");
            return;
        }
    };
    let fim = Instant::now() + Duration::from_secs(segundos);
    while Instant::now() < fim {
        std::thread::sleep(Duration::from_millis(500));
        let e = captura.estado();
        println!(
            "{:<32} nível {:.2}  pacotes {:>4}  erro {:?}",
            e.descricao, e.nivel, e.pacotes, e.erro
        );
    }
}

fn main() {
    let apps = listar_aplicativos().unwrap_or_else(|e| {
        println!("lista falhou: {e}");
        Vec::new()
    });
    for app in &apps {
        println!(
            "{:>6} {} {}",
            app.pid,
            app.nome,
            if app.tocando { "(tocando)" } else { "" }
        );
    }
    let pid = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .or_else(|| apps.iter().find(|a| a.tocando).map(|a| a.pid));

    acompanhar(FonteDeSom::PcInteiro, 5);
    if let Some(pid) = pid {
        acompanhar(FonteDeSom::Aplicativo { pid }, 5);
    }

    println!("--- abrindo e fechando capturas seguidas");
    let mut fontes = vec![FonteDeSom::PcInteiro];
    fontes.extend(apps.iter().map(|a| FonteDeSom::Aplicativo { pid: a.pid }));
    for rodada in 0..20 {
        for &fonte in &fontes {
            let captura = CapturaDeSom::iniciar(fonte, Box::new(|_| {}));
            std::thread::sleep(Duration::from_millis(30 * (rodada % 4)));
            drop(captura);
        }
    }
    println!("terminou sem cair");
}
