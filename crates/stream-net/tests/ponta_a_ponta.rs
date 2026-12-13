//! Transmissão e recepção no mesmo PC, encontrando-se por um servidor de encontro de verdade
//! (`stream-signal`) aberto no próprio teste: convite, sala de espera, identidade, código de
//! segurança e quadros H.264 de mentira de um lado para o outro.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use stream_net::{
    ConfigConexao, Encontro, FaseRecepcao, Identidade, Quadro, Recepcao, Transmissao,
};
use stream_signal::Servidor;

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

fn config(servidor: &Servidor, nome: &str) -> ConfigConexao {
    ConfigConexao {
        encontro: Encontro::Servidor {
            endereco: servidor.endereco().to_string(),
        },
        identidade: Identidade::nova(),
        nome: nome.into(),
        usar_stun: false,
    }
}

#[test]
fn convite_sala_de_espera_e_video() {
    let servidor = Servidor::iniciar("127.0.0.1:0").unwrap();
    let config_ana = config(&servidor, "Ana");
    let config_bia = config(&servidor, "Bia");
    let identidade_ana = config_ana.identidade.clone();
    let identidade_bia = config_bia.identidade.clone();

    let transmissao = Transmissao::iniciar(config_ana).expect("abrir a transmissão");
    let convite = transmissao.convite();
    assert_eq!(convite.len(), 19, "convite curto, sem IP: {convite}");
    assert!(esperar(Duration::from_secs(5), || {
        transmissao.situacao_do_encontro().conectados == 1
    }));

    let recebidos: Arc<Mutex<Vec<(usize, bool)>>> = Arc::default();
    let r = Arc::clone(&recebidos);
    let recepcao = Recepcao::conectar(
        &convite,
        config_bia,
        Box::new(move |q| r.lock().unwrap().push((q.dados.len(), q.contiguo))),
    )
    .expect("convite válido");

    // Bia fica na sala de espera e vê quem transmite (nome e identidade).
    assert!(
        esperar(Duration::from_secs(10), || recepcao.estado().fase
            == FaseRecepcao::Esperando),
        "não chegou à sala de espera: {:?}",
        recepcao.estado().fase
    );
    let anfitriao = recepcao.estado().anfitriao.expect("quem transmite");
    assert_eq!(anfitriao.nome, "Ana");
    assert_eq!(anfitriao.identidade, identidade_ana.publica());
    assert_eq!(anfitriao.resumo, identidade_ana.resumo());

    // Ana vê o pedido da Bia e aceita.
    assert!(esperar(Duration::from_secs(5), || transmissao
        .pedidos()
        .len()
        == 1));
    let pedido = transmissao.pedidos()[0].clone();
    assert_eq!(pedido.pessoa.nome, "Bia");
    assert_eq!(pedido.pessoa.identidade, identidade_bia.publica());
    // Nada de vídeo antes de aceitar.
    assert!(transmissao.espectadores().is_empty());
    transmissao.aceitar(pedido.id);

    assert!(
        esperar(Duration::from_secs(15), || recepcao.estado().fase
            == FaseRecepcao::Conectada),
        "não conectou: {:?}",
        recepcao.estado().fase
    );
    assert!(esperar(Duration::from_secs(5), || transmissao
        .espectadores()
        .first()
        .is_some_and(|e| e.conectado)));
    assert!(transmissao.pedidos().is_empty());
    // O código de segurança é o mesmo dos dois lados.
    let codigo_recepcao = recepcao.estado().codigo_seguranca.expect("código");
    let espectador = transmissao.espectadores()[0].clone();
    assert_eq!(Some(codigo_recepcao), espectador.codigo_seguranca);
    assert_eq!(espectador.pessoa.nome, "Bia");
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
fn recusado_fica_sabendo() {
    let servidor = Servidor::iniciar("127.0.0.1:0").unwrap();
    let transmissao = Transmissao::iniciar(config(&servidor, "Ana")).unwrap();
    let recepcao = Recepcao::conectar(
        &transmissao.convite(),
        config(&servidor, "Caio"),
        Box::new(|_| {}),
    )
    .unwrap();
    assert!(esperar(Duration::from_secs(10), || transmissao
        .pedidos()
        .len()
        == 1));
    transmissao.recusar(transmissao.pedidos()[0].id);
    assert!(esperar(Duration::from_secs(10), || matches!(
        recepcao.estado().fase,
        FaseRecepcao::Encerrada(ref m) if m.contains("recusou")
    )));
    assert!(transmissao.espectadores().is_empty());
}

#[test]
fn quem_espera_sabe_quando_a_transmissao_acaba() {
    let servidor = Servidor::iniciar("127.0.0.1:0").unwrap();
    let transmissao = Transmissao::iniciar(config(&servidor, "Ana")).unwrap();
    let recepcao = Recepcao::conectar(
        &transmissao.convite(),
        config(&servidor, "Bia"),
        Box::new(|_| {}),
    )
    .unwrap();
    assert!(esperar(Duration::from_secs(10), || recepcao.estado().fase
        == FaseRecepcao::Esperando));
    drop(transmissao);
    assert!(esperar(Duration::from_secs(10), || matches!(
        recepcao.estado().fase,
        FaseRecepcao::Encerrada(_)
    )));
}

#[test]
fn outro_convite_nao_acha_a_transmissao() {
    let servidor = Servidor::iniciar("127.0.0.1:0").unwrap();
    let transmissao = Transmissao::iniciar(config(&servidor, "Ana")).unwrap();
    let recepcao = Recepcao::conectar(
        "k7m2-q9xa-4rtz-p8wd",
        config(&servidor, "Intrusa"),
        Box::new(|_| {}),
    )
    .unwrap();
    std::thread::sleep(Duration::from_secs(3));
    assert!(transmissao.pedidos().is_empty());
    assert_eq!(recepcao.estado().fase, FaseRecepcao::Procurando);
    assert!(
        Recepcao::conectar(
            "192.168.0.10:47800",
            config(&servidor, "X"),
            Box::new(|_| {})
        )
        .is_err()
    );
}

#[test]
fn servidor_fora_do_ar_aparece_na_situacao() {
    let mut config = ConfigConexao {
        encontro: Encontro::Servidor {
            endereco: "127.0.0.1:1".into(),
        },
        identidade: Identidade::nova(),
        nome: "Ana".into(),
        usar_stun: false,
    };
    let transmissao = Transmissao::iniciar(config.clone()).unwrap();
    assert!(esperar(Duration::from_secs(10), || transmissao
        .situacao_do_encontro()
        .erro
        .is_some()));
    config.encontro = Encontro::Servidor {
        endereco: String::new(),
    };
    assert!(Transmissao::iniciar(config).is_err());
}
