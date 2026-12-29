//! Testes que usam a internet de verdade (relays Nostr públicos e STUN). Não rodam por
//! padrão: `cargo test -p stream-net --test internet -- --ignored --nocapture`.

use std::time::{Duration, Instant};

use stream_net::{ConfigConexao, Encontro, FaseRecepcao, Identidade, Recepcao, Transmissao};

fn esperar(prazo: Duration, mut condicao: impl FnMut() -> bool) -> bool {
    let fim = Instant::now() + prazo;
    while Instant::now() < fim {
        if condicao() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

#[test]
#[ignore = "usa a internet (relays Nostr e STUN)"]
fn encontro_descentralizado_por_nostr() {
    let config = |nome: &str| ConfigConexao {
        encontro: Encontro::nostr_padrao(),
        identidade: Identidade::nova(),
        nome: nome.into(),
        usar_stun: true,
        abrir_porta: false,
        codecs: Vec::new(),
    };
    let inicio = Instant::now();
    let transmissao = Transmissao::iniciar(config("Ana")).unwrap();
    assert!(esperar(Duration::from_secs(15), || transmissao
        .situacao_do_encontro()
        .conectados
        > 0));
    println!(
        "relays de quem transmite: {:?} ({:?})",
        transmissao.situacao_do_encontro(),
        inicio.elapsed()
    );
    let recepcao =
        Recepcao::conectar(&transmissao.convite(), config("Bia"), Box::new(|_| {})).unwrap();
    assert!(
        esperar(Duration::from_secs(30), || transmissao.pedidos().len() == 1),
        "o pedido não chegou: {:?}",
        recepcao.estado()
    );
    println!("pedido chegou em {:?}", inicio.elapsed());
    transmissao.aceitar(transmissao.pedidos()[0].id);
    assert!(
        esperar(Duration::from_secs(30), || recepcao.estado().fase
            == FaseRecepcao::Conectada),
        "não conectou: {:?}",
        recepcao.estado()
    );
    println!(
        "conectado em {:?}: {:?}",
        inicio.elapsed(),
        recepcao.estado().codigo_seguranca
    );
}
