//! Uma transmissão e uma recepção no mesmo PC: conecta, confere o código de segurança e passa
//! quadros H.264 de mentira de um lado para o outro.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use stream_net::{FaseRecepcao, Quadro, Recepcao, Transmissao};

/// Um "quadro" com a cara de H.264: código de início + cabeçalho NAL + bytes.
fn quadro_falso(n: u32, chave: bool, tamanho: usize) -> Quadro {
    let mut dados = Vec::new();
    if chave {
        dados.extend_from_slice(&[0, 0, 0, 1, 0x67, 0x64, 0x00, 0x28, 0xAC]);
        dados.extend_from_slice(&[0, 0, 0, 1, 0x68, 0xEE, 0x3C, 0x80]);
        dados.extend_from_slice(&[0, 0, 0, 1, 0x65]);
    } else {
        dados.extend_from_slice(&[0, 0, 0, 1, 0x41]);
    }
    // Bytes que nunca formam um código de início (00 00 01).
    dados.extend((0..tamanho).map(|i| ((i as u32 + n) % 250 + 1) as u8));
    Quadro {
        dados: dados.into(),
        tempo_100ns: i64::from(n) * 166_667,
        chave,
    }
}

fn esperar(prazo: Duration, mut condicao: impl FnMut() -> bool) -> bool {
    let fim = Instant::now() + prazo;
    while Instant::now() < fim {
        if condicao() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

#[test]
fn transmite_e_recebe_no_mesmo_pc() {
    let transmissao = Transmissao::iniciar().expect("abrir a transmissão");
    let recebidos: Arc<Mutex<Vec<(usize, bool)>>> = Arc::default();
    let r = Arc::clone(&recebidos);
    let recepcao = Recepcao::conectar(
        &transmissao.codigo_mesmo_pc(),
        Box::new(move |q| r.lock().unwrap().push((q.dados.len(), q.contiguo))),
    )
    .expect("código válido");

    assert!(
        esperar(Duration::from_secs(10), || recepcao.estado().fase
            == FaseRecepcao::Conectada),
        "não conectou: {:?}",
        recepcao.estado().fase
    );
    assert!(esperar(Duration::from_secs(5), || transmissao
        .espectadores()
        .first()
        .is_some_and(|e| e.conectado)));
    // O código de segurança é o mesmo dos dois lados.
    let codigo_recepcao = recepcao.estado().codigo_seguranca.expect("código");
    let codigo_transmissao = transmissao.espectadores()[0]
        .codigo_seguranca
        .clone()
        .expect("código");
    assert_eq!(codigo_recepcao, codigo_transmissao);
    // Quem acabou de entrar pede um quadro-chave.
    assert!(transmissao.quadro_chave_pedido());

    let emissor = transmissao.emissor();
    // Antes do primeiro quadro-chave nada é enviado.
    emissor.enviar(&quadro_falso(0, false, 1000));
    // Um quadro-chave grande (vários pacotes) e quadros comuns.
    emissor.enviar(&quadro_falso(1, true, 300_000));
    for n in 2..60 {
        emissor.enviar(&quadro_falso(n, false, 5_000 + n as usize * 100));
        std::thread::sleep(Duration::from_millis(16));
    }
    assert!(
        esperar(Duration::from_secs(5), || recebidos.lock().unwrap().len()
            >= 59),
        "chegaram {} quadros",
        recebidos.lock().unwrap().len()
    );
    let recebidos = recebidos.lock().unwrap().clone();
    // O primeiro é o quadro-chave inteiro (o comum enviado antes dele foi descartado).
    assert_eq!(recebidos[0].0, quadro_falso(1, true, 300_000).dados.len());
    assert_eq!(recebidos[1].0, quadro_falso(2, false, 5_200).dados.len());

    // Sair do lado de quem assiste tira a pessoa da lista.
    drop(recepcao);
    assert!(esperar(Duration::from_secs(5), || transmissao
        .espectadores()
        .is_empty()));
}

#[test]
fn codigo_errado_da_erro_claro() {
    // Porta onde ninguém escuta.
    let recepcao = Recepcao::conectar("127.0.0.1:1", Box::new(|_| {})).expect("código válido");
    assert!(esperar(Duration::from_secs(8), || matches!(
        recepcao.estado().fase,
        FaseRecepcao::Encerrada(_)
    )));
    assert!(Recepcao::conectar("não é código", Box::new(|_| {})).is_err());
}
