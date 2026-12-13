//! Teste de desenvolvimento, sem interface: captura o monitor principal, codifica na placa,
//! transmite por WebRTC para uma recepção no mesmo PC (encontrando-se por um servidor de
//! encontro aberto aqui mesmo, com convite e aprovação), decodifica e mostra os números.
//!
//! ```powershell
//! cargo run --example ponta_a_ponta -- 8 C:\caminho\quadro.ppm
//! ```
//! (segundos de teste; opcional: salva o último quadro decodificado em .ppm)

use std::sync::Arc;
use std::time::{Duration, Instant};

use stream_capture::{Captura, FonteId, Opcoes};
use stream_decode::Decodificador;
use stream_encode::{Config, Resolucao};
use stream_net::{ConfigConexao, Encontro, Identidade, Quadro, Recepcao, Transmissao};

fn main() {
    let mut args = std::env::args().skip(1);
    let segundos: u64 = args.next().and_then(|s| s.parse().ok()).unwrap_or(8);
    let arquivo = args.next();

    let fontes = stream_capture::listar_fontes().expect("listar fontes");
    let monitor = fontes
        .iter()
        .find(|f| matches!(f.id, FonteId::Monitor(_)))
        .expect("um monitor");
    println!("fonte: {}", monitor.nome);

    let servidor = stream_signal::Servidor::iniciar("127.0.0.1:0").expect("servidor de encontro");
    let config = |nome: &str| ConfigConexao {
        encontro: Encontro::Servidor {
            endereco: servidor.endereco().to_string(),
        },
        identidade: Identidade::nova(),
        nome: nome.into(),
        usar_stun: false,
    };
    let transmissao = Transmissao::iniciar(config("Quem transmite")).expect("abrir transmissão");
    let emissor = transmissao.emissor();
    let destino = Box::new(move |p: &stream_encode::Pacote| {
        emissor.enviar(&Quadro {
            dados: p.dados.as_slice().into(),
            tempo_100ns: p.tempo_100ns,
            chave: p.chave,
        });
    });
    // Resolução de envio: `$env:STREAM_ENVIO = "4k"` (ou 720p, 1080p, 1440p, original).
    let resolucao = match std::env::var("STREAM_ENVIO").unwrap_or_default().as_str() {
        "720p" => Resolucao::P720,
        "1440p" => Resolucao::P1440,
        "4k" | "2160p" => Resolucao::P2160,
        "original" => Resolucao::Original,
        _ => Resolucao::P1080,
    };
    println!("envio: {}", resolucao.nome());
    let config_encoder = Config {
        resolucao,
        ..Config::default()
    };
    let (codificador, painel) = stream_encode::codificador(config_encoder, destino);
    let _captura = Captura::iniciar(
        monitor.id,
        Opcoes::default(),
        Arc::new(|| {}),
        Some(codificador),
    )
    .expect("capturar");

    let decodificador = Arc::new(Decodificador::novo(Arc::new(|| {})));
    let d = Arc::clone(&decodificador);
    let recepcao = Recepcao::conectar(
        &transmissao.convite(),
        config("Quem assiste"),
        Box::new(move |q| d.enviar(q.dados)),
    )
    .expect("conectar");
    // Aprova o pedido assim que ele chegar à sala de espera.
    let espera = Instant::now();
    while transmissao.pedidos().is_empty() && espera.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(20));
    }
    let pedido = transmissao
        .pedidos()
        .first()
        .cloned()
        .expect("pedido de entrada");
    println!(
        "aceitando {} ({})",
        pedido.pessoa.nome, pedido.pessoa.resumo
    );
    transmissao.aceitar(pedido.id);

    let inicio = Instant::now();
    let mut ultimo = None;
    while inicio.elapsed() < Duration::from_secs(segundos) {
        std::thread::sleep(Duration::from_millis(20));
        if transmissao.quadro_chave_pedido() {
            painel.pedir_quadro_chave();
        }
        if decodificador.precisa_quadro_chave() {
            recepcao.pedir_quadro_chave();
        }
        if let Some(q) = decodificador.ultimo_quadro() {
            ultimo = Some(q);
        }
    }

    let enc = painel.estado();
    let rec = recepcao.estado();
    let dec = decodificador.estado();
    println!(
        "encoder: {:?} {}x{} quadros={} chave={} erro={:?}",
        enc.encoder, enc.largura, enc.altura, enc.quadros, enc.quadros_chave, enc.erro
    );
    for e in transmissao.espectadores() {
        println!(
            "espectador {}: conectado={} codigo={:?} enviados={} bytes={}",
            e.pessoa.nome, e.conectado, e.codigo_seguranca, e.quadros, e.bytes
        );
    }
    println!(
        "recepcao: {:?} codigo={:?} quadros={} bytes={}",
        rec.fase, rec.codigo_seguranca, rec.quadros, rec.bytes
    );
    println!(
        "decodificador: {:?} na_placa={} {}x{} quadros={} falhas={} erro={:?}",
        dec.decodificador, dec.na_placa, dec.largura, dec.altura, dec.quadros, dec.falhas, dec.erro
    );
    println!(
        "quadros/s: enviados {:.1}, decodificados {:.1}",
        enc.quadros as f64 / segundos as f64,
        dec.quadros as f64 / segundos as f64
    );
    if let (Some(q), Some(arquivo)) = (ultimo, arquivo) {
        let mut ppm = format!("P6\n{} {}\n255\n", q.largura, q.altura).into_bytes();
        for px in q.rgba.as_chunks::<4>().0 {
            ppm.extend_from_slice(&px[..3]);
        }
        std::fs::write(&arquivo, ppm).expect("salvar");
        println!("quadro salvo em {arquivo}");
    }
}
