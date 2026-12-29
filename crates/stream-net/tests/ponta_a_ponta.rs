//! Transmissão e recepção no mesmo PC, encontrando-se por um servidor de encontro de verdade
//! (`stream-signal`) aberto no próprio teste: convite, sala de espera, identidade, código de
//! segurança e quadros H.264 de mentira de um lado para o outro.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use stream_net::desenho::{Comando, Forma};
use stream_net::{
    Acontecimento, Causa, CodecDeVideo, ConfigConexao, Encontro, FaseRecepcao, Identidade,
    Permissao, Quadro, Recepcao, Resolucao, SituacaoDaImagem, Som, Transmissao, Versao,
};
use stream_signal::Servidor;

fn versao(codec: CodecDeVideo) -> Versao {
    Versao {
        codec,
        resolucao: Resolucao::P1080,
    }
}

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
        versao: versao(CodecDeVideo::H264),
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

/// Espera o anfitrião decidir que versão cada pessoa recebe.
fn esperar_versao(transmissao: &Transmissao) {
    assert!(esperar(Duration::from_secs(5), || {
        let gente = transmissao.espectadores();
        !gente.is_empty() && gente.iter().all(|e| e.versao.is_some())
    }));
}

/// Abre uma transmissão e deixa uma pessoa entrar.
fn dupla(servidor: &Servidor) -> (Transmissao, Recepcao, Arc<Mutex<Vec<QuadroVisto>>>) {
    let transmissao = Transmissao::iniciar(config(servidor, "Ana")).unwrap();
    let (recepcao, vistos) = entrar(servidor, &transmissao, "Bia");
    (transmissao, recepcao, vistos)
}

/// Bytes de cada quadro que chegou.
type QuadroVisto = usize;

fn entrar(
    servidor: &Servidor,
    transmissao: &Transmissao,
    nome: &str,
) -> (Recepcao, Arc<Mutex<Vec<QuadroVisto>>>) {
    let vistos: Arc<Mutex<Vec<QuadroVisto>>> = Arc::default();
    let v = Arc::clone(&vistos);
    let recepcao = Recepcao::conectar(
        &transmissao.convite(),
        config(servidor, nome),
        Box::new(move |q| v.lock().unwrap().push(q.dados.len())),
    )
    .unwrap();
    assert!(esperar(Duration::from_secs(10), || transmissao
        .pedidos()
        .iter()
        .any(|p| p.pessoa.nome == nome)));
    let pedidos = transmissao.pedidos();
    let pedido = pedidos.iter().find(|p| p.pessoa.nome == nome).unwrap();
    transmissao.aceitar(pedido.id);
    assert!(
        esperar(Duration::from_secs(15), || recepcao.estado().fase
            == FaseRecepcao::Conectada
            && !recepcao.estado().pessoas.is_empty()),
        "{nome} não entrou: {:?}",
        recepcao.estado().fase
    );
    esperar_versao(transmissao);
    (recepcao, vistos)
}

fn fim(recepcao: &Recepcao) -> Option<Causa> {
    match recepcao.estado().fase {
        FaseRecepcao::Encerrada(e) => Some(e.causa),
        _ => None,
    }
}

fn config(servidor: &Servidor, nome: &str) -> ConfigConexao {
    ConfigConexao {
        encontro: Encontro::Servidor {
            endereco: servidor.endereco().to_string(),
        },
        identidade: Identidade::nova(),
        nome: nome.into(),
        usar_stun: false,
        abrir_porta: false,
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
    assert_eq!(convite.len(), 39, "32 letras, sem IP: {convite}");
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

    esperar_versao(&transmissao);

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

    esperar_versao(&transmissao);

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
        FaseRecepcao::Encerrada(ref e) if e.codigo() == "ENTRADA-1"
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
        "k7m2-q9xa-4rtz-p8wd-0000-1111-2222-3333",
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
        abrir_porta: false,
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
        versao: versao(CodecDeVideo::H265),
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
        versao: versao(CodecDeVideo::Av1),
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
    // No máximo duas versões ao mesmo tempo: alguém cai no H.264, que todos têm.
    assert!(esperar(Duration::from_secs(5), || transmissao
        .espectadores()
        .iter()
        .all(|e| e.versao.is_some())
        && transmissao.versoes().len() == 2));
    // Espera o plano com os três.
    std::thread::sleep(Duration::from_millis(700));
    let esperados: Vec<CodecDeVideo> = ["Bia", "Caio", "Dani"]
        .iter()
        .map(|nome| {
            let gente = transmissao.espectadores();
            let e = gente.iter().find(|e| e.pessoa.nome == *nome).unwrap();
            e.versao.unwrap().codec
        })
        .collect();
    assert_eq!(esperados[1], H264, "Caio só tem H.264");
    assert!(esperados[0] != esperados[2] || esperados[0] == H264);

    // Cada quadro só vai para quem recebe a versão dele.
    let emissor = transmissao.emissor();
    for _ in 0..3 {
        emissor.enviar(&quadro_falso(1, true, 50_000));
        emissor.enviar(&quadro_hevc(40_000));
        emissor.enviar(&quadro_av1(30_000));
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
    for (chegou, esperado) in recebidos.iter().zip(&esperados) {
        assert!(chegou.lock().unwrap().iter().all(|(c, _)| c == esperado));
    }
    assert_eq!(recepcoes[0].estado().codec, Some(esperados[0]));
}

#[test]
fn encerrar_avisa_na_hora_e_diz_por_que() {
    let servidor = Servidor::iniciar("127.0.0.1:0").unwrap();
    // Quem transmite encerra.
    let (transmissao, recepcao, _) = dupla(&servidor);
    let inicio = Instant::now();
    drop(transmissao);
    assert!(esperar(Duration::from_secs(3), || fim(&recepcao).is_some()));
    assert_eq!(fim(&recepcao), Some(Causa::TransmissaoTerminou));
    assert!(
        inicio.elapsed() < Duration::from_secs(2),
        "demorou {:?}",
        inicio.elapsed()
    );

    // Quem transmite remove alguém; a transmissão segue para os outros.
    let (transmissao, bia, _) = dupla(&servidor);
    let (caio, _) = entrar(&servidor, &transmissao, "Caio");
    let id = transmissao.espectadores()[0].id;
    transmissao.remover(id);
    assert!(esperar(Duration::from_secs(2), || fim(&bia).is_some()));
    assert_eq!(fim(&bia), Some(Causa::Removido));
    assert_eq!(fim(&caio), None);
    // Remover não é falha.
    assert!(transmissao.falhas().is_empty());

    // Quem assiste sai: some da lista na hora.
    drop(caio);
    assert!(esperar(Duration::from_secs(2), || transmissao
        .espectadores()
        .is_empty()));
}

#[test]
fn pausar_nao_deixa_sair_nada() {
    let servidor = Servidor::iniciar("127.0.0.1:0").unwrap();
    let (transmissao, recepcao, vistos) = dupla(&servidor);
    let emissor = transmissao.emissor();
    emissor.enviar(&quadro_falso(1, true, 20_000));
    assert!(esperar(Duration::from_secs(3), || !vistos
        .lock()
        .unwrap()
        .is_empty()));

    transmissao.definir_imagem(SituacaoDaImagem::Pausada);
    assert!(esperar(Duration::from_secs(1), || recepcao.estado().imagem
        == SituacaoDaImagem::Pausada));
    std::thread::sleep(Duration::from_millis(200));
    let antes = (vistos.lock().unwrap().len(), recepcao.estado().bytes);
    for n in 2..20 {
        emissor.enviar(&quadro_falso(n, true, 20_000));
        emissor.enviar_som(&Som {
            dados: vec![0xFC, 1, 2].into(),
            tempo_100ns: i64::from(n) * 200_000,
        });
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(300));
    let depois = (vistos.lock().unwrap().len(), recepcao.estado().bytes);
    assert_eq!(antes, depois, "vazou imagem ou som durante a pausa");
    assert_eq!(recepcao.estado().fase, FaseRecepcao::Conectada);

    // Ao voltar, recomeça de um quadro-chave.
    let _ = transmissao.quadro_chave_pedido();
    transmissao.definir_imagem(SituacaoDaImagem::Ativa);
    assert!(transmissao.quadro_chave_pedido());
    emissor.enviar(&quadro_falso(30, false, 5_000));
    emissor.enviar(&quadro_falso(31, true, 33_000));
    let inteiro = quadro_falso(31, true, 33_000).dados.len();
    assert!(esperar(Duration::from_secs(3), || vistos
        .lock()
        .unwrap()
        .len()
        > antes.0));
    assert_eq!(vistos.lock().unwrap()[antes.0], inteiro);
}

#[test]
fn cada_um_escolhe_a_propria_resolucao() {
    let servidor = Servidor::iniciar("127.0.0.1:0").unwrap();
    let (transmissao, bia, _) = dupla(&servidor);
    let (caio, _) = entrar(&servidor, &transmissao, "Caio");
    caio.escolher_resolucao(Some(Resolucao::P720));
    assert!(esperar(Duration::from_secs(3), || caio.estado().resolucao
        == Some(Resolucao::P720)));
    assert_eq!(bia.estado().resolucao, Some(Resolucao::P1080));
    assert_eq!(transmissao.versoes().len(), 2);
    // Pedir mais do que quem transmite oferece dá o máximo dela.
    caio.escolher_resolucao(Some(Resolucao::P1440));
    assert!(esperar(Duration::from_secs(3), || caio.estado().resolucao
        == Some(Resolucao::P1080)));
    transmissao.definir_video(Resolucao::P720, 60);
    assert!(esperar(Duration::from_secs(3), || {
        bia.estado().resolucao == Some(Resolucao::P720) && transmissao.versoes().len() == 1
    }));
    // Os dois sabem o novo máximo, para só oferecer o que existe.
    assert!(esperar(Duration::from_secs(3), || {
        bia.estado().maximo == Some(Resolucao::P720)
            && caio.estado().maximo == Some(Resolucao::P720)
    }));
}

#[test]
fn todos_sabem_quem_entra_e_quem_sai() {
    let servidor = Servidor::iniciar("127.0.0.1:0").unwrap();
    let (transmissao, bia, _) = dupla(&servidor);
    assert!(bia.acontecimentos().contains(&Acontecimento::Aceito));
    let (caio, _) = entrar(&servidor, &transmissao, "Caio");
    assert!(esperar(Duration::from_secs(2), || bia
        .estado()
        .pessoas
        .len()
        == 2));
    let vistos = bia.acontecimentos();
    // Quem ainda não foi aceito não tem o nome mostrado aos outros.
    assert!(vistos.contains(&Acontecimento::Pedido(None)), "{vistos:?}");
    assert!(vistos.contains(&Acontecimento::Entrou("Caio".into())));
    assert_ne!(bia.estado().voce, caio.estado().voce);
    drop(caio);
    assert!(esperar(Duration::from_secs(2), || bia
        .estado()
        .pessoas
        .len()
        == 1));
    assert!(
        bia.acontecimentos()
            .contains(&Acontecimento::Saiu("Caio".into()))
    );
    let aqui = transmissao.acontecimentos();
    assert!(aqui.contains(&Acontecimento::Pedido(Some("Bia".into()))));
    assert!(aqui.contains(&Acontecimento::Saiu("Caio".into())));
}

#[test]
fn desenho_so_com_permissao() {
    let servidor = Servidor::iniciar("127.0.0.1:0").unwrap();
    let (transmissao, bia, _) = dupla(&servidor);
    let id = transmissao.espectadores()[0].id;
    let traco = |id| Comando::Comecar {
        id,
        forma: Forma::Lapis,
        cor: [255, 0, 0],
        espessura: 4,
        em: [0.5, 0.5],
        texto: String::new(),
    };
    // Bloqueada no começo, mesmo com permissão dada.
    transmissao.definir_permissao(id, Permissao::Desenhar);
    bia.desenhar("Bia", traco(1));
    std::thread::sleep(Duration::from_millis(300));
    assert!(transmissao.lousa().tracos.is_empty());

    transmissao.definir_interacao(true);
    assert!(esperar(Duration::from_secs(2), || bia.estado().permissao
        == Permissao::Desenhar));
    bia.desenhar("Bia", traco(2));
    assert!(esperar(Duration::from_secs(2), || transmissao
        .lousa()
        .tracos
        .len()
        == 1));
    assert_eq!(transmissao.lousa().tracos[0].autor, id);

    // Só apontar: marca aparece, traço não.
    transmissao.definir_permissao(id, Permissao::Apontar);
    assert!(esperar(Duration::from_secs(2), || bia.estado().permissao
        == Permissao::Apontar));
    bia.desenhar("Bia", traco(3));
    bia.desenhar(
        "Bia",
        Comando::Apontar {
            em: [0.2, 0.2],
            quadro: 0,
        },
    );
    assert!(esperar(Duration::from_secs(1), || !transmissao
        .lousa()
        .marcas
        .is_empty()));
    assert_eq!(transmissao.lousa().tracos.len(), 1);

    // Quem entra depois recebe o que já estava desenhado, e o de quem transmite vai a todos.
    transmissao.desenhar("Ana", traco(1));
    let (caio, _) = entrar(&servidor, &transmissao, "Caio");
    assert!(esperar(Duration::from_secs(2), || caio
        .lousa()
        .tracos
        .len()
        == 2));
    transmissao.desenhar("Ana", Comando::Limpar { autor: None });
    assert!(esperar(Duration::from_secs(2), || caio
        .lousa()
        .tracos
        .is_empty()
        && bia.lousa().tracos.is_empty()));
}

#[test]
fn recusado_nao_volta_com_outro_nome() {
    let servidor = Servidor::iniciar("127.0.0.1:0").unwrap();
    let transmissao = Transmissao::iniciar(config(&servidor, "Ana")).unwrap();
    let mut c = config(&servidor, "Caio");
    let pedir = |c: &ConfigConexao| {
        Recepcao::conectar(&transmissao.convite(), c.clone(), Box::new(|_| {})).unwrap()
    };
    let recepcao = pedir(&c);
    assert!(esperar(Duration::from_secs(10), || transmissao
        .pedidos()
        .len()
        == 1));
    transmissao.recusar(transmissao.pedidos()[0].id);
    assert!(esperar(Duration::from_secs(5), || fim(&recepcao)
        == Some(Causa::Recusado)));
    c.nome = "Outra pessoa".into();
    let de_novo = pedir(&c);
    assert!(esperar(Duration::from_secs(10), || fim(&de_novo)
        == Some(Causa::Recusado)));
    assert!(transmissao.pedidos().is_empty());
}

#[test]
fn convite_de_outra_pessoa_nao_e_respondido() {
    // Alguém que conhece a sala mas não é quem fez o convite não consegue se passar por ela:
    // aqui a transmissão responde com outra identidade e quem assiste ignora.
    let servidor = Servidor::iniciar("127.0.0.1:0").unwrap();
    let transmissao = Transmissao::iniciar(config(&servidor, "Ana")).unwrap();
    let outra = Transmissao::iniciar(config(&servidor, "Eva")).unwrap();
    // Segredo de uma com a identidade da outra: não é um convite de ninguém.
    let misturado = format!("{}{}", &outra.convite()[..20], &transmissao.convite()[20..]);
    let recepcao =
        Recepcao::conectar(&misturado, config(&servidor, "Bia"), Box::new(|_| {})).unwrap();
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(recepcao.estado().fase, FaseRecepcao::Procurando);
    assert!(transmissao.pedidos().is_empty() && outra.pedidos().is_empty());
}
