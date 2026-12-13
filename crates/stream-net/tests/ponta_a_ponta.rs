//! Transmissão e recepção no mesmo PC, encontrando-se por um servidor de encontro de verdade
//! (`stream-signal`) aberto no próprio teste: convite, sala de espera, identidade, código de
//! segurança e quadros H.264 de mentira de um lado para o outro.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use stream_net::{
    CodecDeVideo, ConfigConexao, Encontro, FaseRecepcao, Identidade, Quadro, Recepcao, Som,
    Transmissao,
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
        codec: CodecDeVideo::H264,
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
        codecs: Vec::new(),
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
fn som_chega_no_mesmo_relogio_do_video() {
    let servidor = Servidor::iniciar("127.0.0.1:0").unwrap();
    let transmissao = Transmissao::iniciar(config(&servidor, "Ana")).unwrap();
    let videos: Arc<Mutex<Vec<i64>>> = Arc::default();
    let sons: Arc<Mutex<Vec<(i64, usize)>>> = Arc::default();
    let (v, s) = (Arc::clone(&videos), Arc::clone(&sons));
    let recepcao = Recepcao::conectar_com_som(
        &transmissao.convite(),
        config(&servidor, "Bia"),
        Box::new(move |q| v.lock().unwrap().push(q.tempo_100ns)),
        Box::new(move |som| s.lock().unwrap().push((som.tempo_100ns, som.dados.len()))),
    )
    .unwrap();
    assert!(esperar(Duration::from_secs(10), || transmissao
        .pedidos()
        .len()
        == 1));
    transmissao.aceitar(transmissao.pedidos()[0].id);
    assert!(esperar(Duration::from_secs(15), || recepcao.estado().fase
        == FaseRecepcao::Conectada));
    assert!(esperar(Duration::from_secs(5), || transmissao
        .espectadores()
        .first()
        .is_some_and(|e| e.conectado)));

    // Relógio de quem transmite bem longe do zero, como o contador do Windows depois de dias
    // ligado: quem assiste recebe os tempos a partir de uma origem comum.
    let base: i64 = 3_600 * 24 * 10_000_000;
    let emissor = transmissao.emissor();
    let mut quadro = quadro_falso(0, true, 2_000);
    quadro.tempo_100ns = base;
    emissor.enviar(&quadro);
    for n in 0..20i64 {
        emissor.enviar_som(&Som {
            dados: vec![0xFC, n as u8, 1, 2, 3].into(),
            tempo_100ns: base + 1_000_000 + n * 200_000,
        });
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        esperar(Duration::from_secs(5), || sons.lock().unwrap().len() >= 20
            && !videos.lock().unwrap().is_empty()),
        "chegaram {} pacotes de som",
        sons.lock().unwrap().len()
    );
    let video = videos.lock().unwrap()[0];
    let sons = sons.lock().unwrap().clone();
    // 100 ms depois do quadro, de 20 em 20 ms (o RTP do vídeo arredonda para 1/90 000 s).
    for (n, (tempo, tamanho)) in sons.iter().enumerate() {
        let esperado = 1_000_000 + n as i64 * 200_000;
        assert!(
            (tempo - video - esperado).abs() < 200,
            "som {n}: {} em vez de {esperado}",
            tempo - video
        );
        assert_eq!(*tamanho, 5);
    }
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
        codecs: Vec::new(),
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

/// Quadro-chave de mentira em HEVC (VPS, SPS, PPS e IDR, com cabeçalho NAL de 2 bytes).
fn quadro_hevc(tamanho: usize) -> Quadro {
    let mut dados = Vec::new();
    for tipo in [32u8, 33, 34, 19] {
        dados.extend_from_slice(&[0, 0, 0, 1, tipo << 1, 1, 0x0C]);
    }
    dados.extend((0..tamanho).map(|i| (i % 250 + 1) as u8));
    Quadro {
        codec: CodecDeVideo::H265,
        dados: dados.into(),
        tempo_100ns: 0,
        chave: true,
    }
}

/// Quadro-chave de mentira em AV1: cabeçalho de sequência e um quadro, OBUs com tamanho.
fn quadro_av1(tamanho: usize) -> Quadro {
    let mut dados = vec![0x0A, 3, 0, 0, 0];
    dados.push(0x32);
    // Tamanho em LEB128.
    let mut resto = tamanho;
    loop {
        let byte = (resto & 0x7F) as u8;
        resto >>= 7;
        if resto == 0 {
            dados.push(byte);
            break;
        }
        dados.push(byte | 0x80);
    }
    dados.extend((0..tamanho).map(|i| (i % 250 + 1) as u8));
    Quadro {
        codec: CodecDeVideo::Av1,
        dados: dados.into(),
        tempo_100ns: 0,
        chave: true,
    }
}

#[test]
fn cada_pessoa_recebe_o_melhor_codec_que_os_dois_tem() {
    use CodecDeVideo::*;
    let servidor = Servidor::iniciar("127.0.0.1:0").unwrap();
    let mut config_ana = config(&servidor, "Ana");
    config_ana.codecs = vec![H264, H265, Av1];
    let transmissao = Transmissao::iniciar(config_ana).unwrap();

    // Bia decodifica HEVC, Caio só H.264, Dani AV1.
    let pessoas = [
        ("Bia", vec![H265, H264]),
        ("Caio", vec![H264]),
        ("Dani", vec![Av1, H264]),
    ];
    let mut recepcoes = Vec::new();
    let mut recebidos = Vec::new();
    for (nome, codecs) in pessoas {
        let mut c = config(&servidor, nome);
        c.codecs = codecs;
        let chegou: Arc<Mutex<Vec<(CodecDeVideo, usize)>>> = Arc::default();
        let r = Arc::clone(&chegou);
        let recepcao = Recepcao::conectar(
            &transmissao.convite(),
            c,
            Box::new(move |q| r.lock().unwrap().push((q.codec, q.dados.len()))),
        )
        .unwrap();
        assert!(esperar(Duration::from_secs(10), || transmissao
            .pedidos()
            .iter()
            .any(|p| p.pessoa.nome == nome)));
        let id = transmissao
            .pedidos()
            .iter()
            .find(|p| p.pessoa.nome == nome)
            .unwrap()
            .id;
        transmissao.aceitar(id);
        assert!(
            esperar(Duration::from_secs(15), || recepcao.estado().fase
                == FaseRecepcao::Conectada),
            "{nome} não conectou"
        );
        recepcoes.push(recepcao);
        recebidos.push(chegou);
    }
    assert!(esperar(Duration::from_secs(5), || transmissao
        .espectadores()
        .iter()
        .filter(|e| e.conectado)
        .count()
        == 3));
    assert_eq!(transmissao.codecs_em_uso(), vec![Av1, H265, H264]);
    for espectador in transmissao.espectadores() {
        let esperado = match espectador.pessoa.nome.as_str() {
            "Bia" => H265,
            "Caio" => H264,
            _ => Av1,
        };
        assert_eq!(
            espectador.codec,
            Some(esperado),
            "{}",
            espectador.pessoa.nome
        );
    }

    // Cada quadro só vai para quem negociou o codec dele.
    let emissor = transmissao.emissor();
    let h264 = quadro_falso(1, true, 50_000);
    let hevc = quadro_hevc(40_000);
    let av1 = quadro_av1(30_000);
    for _ in 0..3 {
        emissor.enviar(&h264);
        emissor.enviar(&hevc);
        emissor.enviar(&av1);
        std::thread::sleep(Duration::from_millis(30));
    }
    assert!(
        esperar(Duration::from_secs(5), || recebidos.iter().all(|r| r
            .lock()
            .unwrap()
            .len()
            >= 3)),
        "faltou quadro"
    );
    let codecs_recebidos: Vec<Vec<CodecDeVideo>> = recebidos
        .iter()
        .map(|r| r.lock().unwrap().iter().map(|(c, _)| *c).collect())
        .collect();
    assert!(codecs_recebidos[0].iter().all(|&c| c == H265));
    assert!(codecs_recebidos[1].iter().all(|&c| c == H264));
    assert!(codecs_recebidos[2].iter().all(|&c| c == Av1));
    // H.264 e HEVC chegam inteiros; o AV1 chega com o mesmo conteúdo de imagem.
    assert_eq!(recebidos[0].lock().unwrap()[0].1, hevc.dados.len());
    assert_eq!(recebidos[1].lock().unwrap()[0].1, h264.dados.len());
    assert!(recebidos[2].lock().unwrap()[0].1 >= 30_000);
    assert_eq!(recepcoes[0].estado().codec, Some(H265));
}
