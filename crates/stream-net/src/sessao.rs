//! Uma sessão WebRTC entre dois PCs, rodando numa thread própria.
//!
//! O `Rtc` do str0m não faz rede sozinho ("sans I/O"): esta thread lê os sockets UDP, passa os
//! pacotes para ele, manda pela rede o que ele pede e entrega os eventos (conectou, chegou vídeo
//! ou som, pediram quadro-chave). Tudo o que mexe na sessão chega por uma única fila
//! ([`Entrada`]): os pacotes UDP (das threads de leitura), os quadros e o som para enviar e o
//! pedido de parar. Assim a
//! thread dorme até a próxima coisa acontecer, sem atraso e sem gastar processador.

use std::collections::VecDeque;
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use str0m::bwe::{Bitrate, BweKind};
use str0m::channel::ChannelId;
use str0m::format::Codec;
use str0m::media::{Frequency, KeyframeRequestKind, MediaKind, MediaTime, Mid, Pt};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc, RtcConfig};

use crate::avisos::{self, Aviso, SituacaoDaImagem};
use crate::desenho::Limite;
use crate::erros::classificar;
use crate::placas::{ip_da_rede_local, ips_locais};
use crate::porta::{PortaAberta, Roteador};
use crate::qualidade::Versao;
use crate::recepcao::{QuadroRecebido, SomRecebido};
use crate::{Causa, CodecDeVideo, Diagnostico, ErroRede, Quadro, Som, codigo_de_seguranca, stun};

/// Tamanho da fila de cada sessão (pacotes UDP e quadros).
pub const TAMANHO_DA_FILA: usize = 1024;

/// Quanto esperar a conexão direta abrir antes de desistir.
const PRAZO_PARA_CONECTAR: Duration = Duration::from_secs(20);

/// Quanto tempo gastar mandando a despedida.
const PRAZO_DA_DESPEDIDA: Duration = Duration::from_millis(300);

/// Banda suposta até a primeira medida. A estimativa (GCC) acha o valor certo em segundos.
const BANDA_INICIAL: u64 = 6_000_000;

/// Intervalo mínimo entre dois pedidos de quadro-chave de quem assiste.
const INTERVALO_DE_PEDIDOS: Duration = Duration::from_millis(500);

/// Buffers dos sockets UDP: um quadro-chave em 4K passa de 1 MB.
const BUFFER_DO_SOCKET: usize = 4 * 1024 * 1024;

/// O relógio do vídeo e do som começa um pouco antes do primeiro quadro ou pacote de som da
/// sessão, para que um pacote um pouco mais antigo que o primeiro não fique com tempo negativo.
const FOLGA_DA_ORIGEM_100NS: i64 = 10 * 10_000_000;

/// O que a thread da sessão recebe.
pub enum Entrada {
    Udp {
        dados: Vec<u8>,
        origem: SocketAddr,
        destino: SocketAddr,
    },
    /// Quadro de vídeo para enviar (só em quem transmite).
    Quadro(Quadro),
    /// Pacote de som (Opus) para enviar (só em quem transmite).
    Som(Som),
    /// Pedir um quadro-chave a quem transmite (só em quem assiste).
    PedirChave,
    /// Mandar um aviso à outra ponta.
    Aviso(Aviso),
    /// Encerrar, com o motivo que aparece na tela.
    Parar(Causa),
}

/// Situação da sessão, lida pela interface.
#[derive(Debug, Clone, Default)]
pub struct EstadoSessao {
    /// A conexão direta e cifrada abriu (ICE + DTLS).
    pub conectada: bool,
    /// Código de segurança dos dois certificados DTLS.
    pub codigo_seguranca: Option<String>,
    /// Codec do vídeo que está indo ou chegando.
    pub codec: Option<CodecDeVideo>,
    /// Codecs que os dois lados têm em comum, do melhor para o pior (em quem transmite).
    pub codecs: Vec<CodecDeVideo>,
    /// Versão que esta sessão deve enviar (em quem transmite, decidida pelo anfitrião).
    pub versao: Option<Versao>,
    /// Máximo de quem transmite já contado a esta pessoa.
    pub maximo_avisado: Option<stream_core::Resolucao>,
    /// Banda que valeria a pena ter, para a medição saber até onde procurar.
    pub banda_desejada: u64,
    /// Banda medida, em bits por segundo.
    pub banda: Option<u64>,
    pub quadros: u64,
    pub bytes: u64,
    /// Último sinal de vida da outra ponta.
    pub ultimo_sinal: Option<Instant>,
    /// Por que a sessão terminou (`None` enquanto está ativa).
    pub fim: Option<ErroRede>,
}

pub type Compartilhado = Arc<Mutex<EstadoSessao>>;

pub fn travar<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Papel deste lado na sessão.
pub enum Papel {
    Transmite {
        /// Avisa o encoder que precisa de um quadro-chave (alguém entrou ou perdeu pacotes).
        pedido_chave: Arc<AtomicBool>,
        /// A fila desta sessão encheu e um quadro foi descartado: esperar o próximo quadro-chave.
        perdeu_quadro: Arc<AtomicBool>,
        /// Situação da imagem, comum a todas as sessões.
        imagem: Arc<Mutex<SituacaoDaImagem>>,
    },
    Assiste {
        ao_receber: Box<dyn FnMut(QuadroRecebido) + Send>,
        ao_receber_som: Box<dyn FnMut(SomRecebido) + Send>,
    },
}

/// Quem está em cada ponta e o que cada uma descobriu da própria rede.
pub struct Pontas {
    pub minha_identidade: [u8; 32],
    pub outra_identidade: [u8; 32],
    pub meu_diagnostico: Diagnostico,
    pub outro_diagnostico: Option<Diagnostico>,
}

/// Codec do str0m para cada codec nosso, e o contrário.
pub fn codec_rtp(codec: CodecDeVideo) -> Codec {
    match codec {
        CodecDeVideo::Av1 => Codec::Av1,
        CodecDeVideo::H265 => Codec::H265,
        CodecDeVideo::H264 => Codec::H264,
    }
}

pub fn codec_de_video(codec: Codec) -> Option<CodecDeVideo> {
    CodecDeVideo::PREFERENCIA
        .into_iter()
        .find(|&c| codec_rtp(c) == codec)
}

/// Configuração comum aos dois lados. `codecs` são os codecs de vídeo que esta ponta aceita:
/// a oferta de quem transmite lista os dele e a resposta de quem assiste fica só com os que os
/// dois têm.
pub fn nova_rtc(codecs: &[CodecDeVideo]) -> Rtc {
    RtcConfig::new()
        .set_crypto_provider(Arc::new(str0m::crypto::from_feature_flags()))
        .clear_codecs()
        .enable_av1(codecs.contains(&CodecDeVideo::Av1))
        .enable_h265(codecs.contains(&CodecDeVideo::H265))
        .enable_h264(codecs.contains(&CodecDeVideo::H264))
        // Som em Opus, sem redundância (RED): um pacote perdido vira 20 ms de silêncio.
        .enable_opus(true, false)
        // Guarda pacotes suficientes para um quadro-chave grande e os reenvios (NACK).
        .set_send_buffer_video(4000)
        // Mede a banda de quem recebe (GCC): é a base da qualidade automática.
        .enable_bwe(Some(Bitrate::bps(BANDA_INICIAL)))
        .build(Instant::now())
}

/// Sockets UDP da sessão e as threads que leem cada um.
pub struct Sockets {
    sockets: Vec<UdpSocket>,
    parar: Arc<AtomicBool>,
    leitores: Vec<JoinHandle<()>>,
    /// Porta aberta no roteador; fecha junto com os sockets.
    _porta: Option<PortaAberta>,
}

impl Sockets {
    /// Abre um socket UDP por endereço local, registra cada um como candidato ICE e começa a
    /// ler. Com `usar_stun`, também pergunta a servidores STUN o endereço público de cada socket
    /// (candidato "server reflexive"), para conectar PCs em redes diferentes; com `roteador`,
    /// pede a ele para abrir uma porta. Leva alguns segundos no pior caso.
    pub fn abrir(
        rtc: &mut Rtc,
        fila: &SyncSender<Entrada>,
        usar_stun: bool,
        roteador: Option<&Roteador>,
    ) -> Result<(Self, Diagnostico), ErroRede> {
        let mut diagnostico = Diagnostico {
            usou_stun: usar_stun,
            ..Diagnostico::default()
        };
        let mut sockets = Vec::new();
        for ip in ips_locais() {
            let Ok(socket) = abrir_socket(SocketAddr::new(ip, 0)) else {
                continue;
            };
            let endereco = socket.local_addr()?;
            let Ok(candidato) = Candidate::host(endereco, "udp") else {
                continue;
            };
            rtc.add_local_candidate(candidato);
            diagnostico.ipv6 |= ip.is_ipv6() && stun::publico(&ip);
            sockets.push((socket, endereco));
        }
        if sockets.is_empty() {
            return Err(ErroRede::interno("não deu para abrir nenhuma porta UDP"));
        }

        let servidores = if usar_stun {
            stun::resolver_servidores()
        } else {
            stun::Servidores::default()
        };
        diagnostico.dns = !servidores.enderecos.is_empty();
        diagnostico.dns_reserva = servidores.pela_reserva;
        let principal = ip_da_rede_local();
        // Todos ao mesmo tempo: uma placa sem saída para a internet não atrasa as outras.
        let (publicos, porta) = thread::scope(|s| {
            let perguntas: Vec<_> = sockets
                .iter()
                .map(|(socket, endereco)| {
                    let servidores = &servidores.enderecos;
                    let loopback = endereco.ip().is_loopback();
                    s.spawn(move || {
                        if loopback {
                            stun::Publico::default()
                        } else {
                            stun::endereco_publico(socket, servidores)
                        }
                    })
                })
                .collect();
            let porta = roteador.and_then(|r| {
                sockets.iter().find_map(|(_, e)| match e {
                    SocketAddr::V4(e) if Some(*e.ip()) == principal => r.abrir(*e),
                    _ => None,
                })
            });
            let publicos: Vec<_> = perguntas
                .into_iter()
                .map(|p| p.join().unwrap_or_default())
                .collect();
            (publicos, porta)
        });
        for ((_, endereco), publico) in sockets.iter().zip(&publicos) {
            let Some(de_fora) = publico.endereco else {
                continue;
            };
            diagnostico.stun = true;
            if endereco.ip() == principal.map_or(endereco.ip(), std::net::IpAddr::V4) {
                diagnostico.nat_simetrico |= publico.simetrico;
            }
            if de_fora != *endereco
                && let Ok(candidato) = Candidate::server_reflexive(de_fora, *endereco, "udp")
            {
                rtc.add_local_candidate(candidato);
            }
        }
        if let Some(porta) = &porta {
            diagnostico.porta_aberta = true;
            // O roteador garante esta porta para qualquer destino: não há mais NAT simétrico.
            diagnostico.nat_simetrico = false;
            if let Some((_, endereco)) = sockets
                .iter()
                .find(|(_, e)| principal.is_some_and(|p| e.ip() == p))
                && let Ok(candidato) = Candidate::server_reflexive(porta.externo, *endereco, "udp")
            {
                rtc.add_local_candidate(candidato);
            }
        }

        let parar = Arc::new(AtomicBool::new(false));
        let mut aberto = Self {
            sockets: Vec::new(),
            parar: Arc::clone(&parar),
            leitores: Vec::new(),
            _porta: porta,
        };
        for (socket, endereco) in sockets {
            let leitor = socket.try_clone()?;
            let fila = fila.clone();
            let parar = Arc::clone(&parar);
            aberto.leitores.push(
                thread::Builder::new()
                    .name("udp".into())
                    .spawn(move || ler_socket(leitor, endereco, fila, parar))?,
            );
            aberto.sockets.push(socket);
        }
        Ok((aberto, diagnostico))
    }

    fn enviar(&self, origem: SocketAddr, destino: SocketAddr, dados: &[u8]) {
        let socket = self
            .sockets
            .iter()
            .find(|s| s.local_addr().is_ok_and(|a| a == origem))
            .or_else(|| self.sockets.first());
        if let Some(socket) = socket {
            // Pacote perdido é normal em UDP: o WebRTC reenvia o que for preciso.
            let _ = socket.send_to(dados, destino);
        }
    }
}

impl Drop for Sockets {
    fn drop(&mut self) {
        self.parar.store(true, Ordering::Relaxed);
        for leitor in self.leitores.drain(..) {
            let _ = leitor.join();
        }
    }
}

fn abrir_socket(endereco: SocketAddr) -> std::io::Result<UdpSocket> {
    use socket2::{Domain, Socket, Type};
    let socket = Socket::new(Domain::for_address(endereco), Type::DGRAM, None)?;
    // Se o sistema não aceitar o tamanho, fica o padrão.
    let _ = socket.set_recv_buffer_size(BUFFER_DO_SOCKET);
    let _ = socket.set_send_buffer_size(BUFFER_DO_SOCKET);
    if endereco.is_ipv6() {
        let _ = socket.set_only_v6(true);
    }
    socket.bind(&endereco.into())?;
    let socket: UdpSocket = socket.into();
    // Acorda de vez em quando para ver se a sessão acabou.
    socket.set_read_timeout(Some(Duration::from_millis(200)))?;
    Ok(socket)
}

fn ler_socket(
    socket: UdpSocket,
    local: SocketAddr,
    fila: SyncSender<Entrada>,
    parar: Arc<AtomicBool>,
) {
    let mut buffer = vec![0u8; 2048];
    while !parar.load(Ordering::Relaxed) {
        match socket.recv_from(&mut buffer) {
            Ok((n, origem)) => {
                let entrada = Entrada::Udp {
                    dados: buffer[..n].to_vec(),
                    origem,
                    destino: local,
                };
                if fila.send(entrada).is_err() {
                    return;
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            // No Windows, um "porta inalcançável" de um pacote anterior volta como erro aqui
            // (ConnectionReset); não quer dizer que este socket parou.
            Err(_) => thread::sleep(Duration::from_millis(5)),
        }
    }
}

/// Como a sessão acabou.
enum Fim {
    /// Pediram deste lado: a outra ponta precisa saber.
    Aqui(Causa),
    /// A outra ponta encerrou ou a conexão falhou.
    La(ErroRede),
}

fn erro_webrtc(e: impl std::fmt::Display) -> Fim {
    Fim::La(ErroRede::interno(format!("erro na sessão WebRTC: {e}")))
}

/// A sessão em si: o `Rtc`, os sockets e o estado do vídeo.
pub struct Sessao {
    rtc: Rtc,
    sockets: Sockets,
    papel: Papel,
    pontas: Pontas,
    estado: Compartilhado,
    inicio: Instant,
    /// Recebe os avisos da outra ponta (os que não são da própria sessão).
    ao_avisar: Box<dyn FnMut(Aviso) + Send>,
    /// Canal de avisos, quando abrir, e o que ficou para mandar.
    canal: Option<ChannelId>,
    avisos_a_mandar: VecDeque<Aviso>,
    limite_de_avisos: Limite,
    ultimo_sinal_mandado: Option<Instant>,
    /// Chegou algum pacote da outra ponta.
    recebeu: bool,
    banda_pedida: u64,
    /// Vídeo enviado (quem transmite): mídia e tipo de pacote de cada codec negociado.
    envio: Option<(Mid, Vec<(CodecDeVideo, Pt)>)>,
    /// Versão do último quadro enviado: ao trocar, espera um quadro-chave da nova.
    versao_enviada: Option<Versao>,
    /// Mídia de vídeo criada na oferta de quem transmite.
    mid_envio: Option<Mid>,
    /// Só envia a partir do próximo quadro-chave (quem acabou de entrar não decodifica o resto).
    esperando_chave: bool,
    /// Vídeo recebido (quem assiste).
    recebimento: Option<Mid>,
    ultimo_pedido: Option<Instant>,
    /// Som enviado (quem transmite): mídia e tipo de pacote Opus negociados.
    envio_som: Option<(Mid, Pt)>,
    /// Mídia de som criada na oferta de quem transmite.
    mid_som: Option<Mid>,
    /// Início do relógio comum ao vídeo e ao som desta sessão (unidades de 100 ns do PC de
    /// quem transmite). Os dois usam a mesma origem para quem assiste poder sincronizá-los.
    origem: Option<i64>,
}

impl Sessao {
    pub fn nova(
        rtc: Rtc,
        sockets: Sockets,
        papel: Papel,
        pontas: Pontas,
        estado: Compartilhado,
        ao_avisar: Box<dyn FnMut(Aviso) + Send>,
    ) -> Self {
        Self {
            rtc,
            sockets,
            papel,
            pontas,
            estado,
            inicio: Instant::now(),
            ao_avisar,
            canal: None,
            avisos_a_mandar: VecDeque::new(),
            limite_de_avisos: Limite::novo(150.0, 300.0),
            ultimo_sinal_mandado: None,
            recebeu: false,
            banda_pedida: 0,
            envio: None,
            versao_enviada: None,
            mid_envio: None,
            esperando_chave: true,
            recebimento: None,
            ultimo_pedido: None,
            envio_som: None,
            mid_som: None,
            origem: None,
        }
    }

    /// Quem transmite faz a oferta e já sabe quais são as mídias de vídeo e de som.
    pub fn com_midias_de_envio(mut self, video: Mid, som: Mid) -> Self {
        self.mid_envio = Some(video);
        self.mid_som = Some(som);
        self
    }

    /// Tipo de pacote negociado para enviar um codec numa mídia.
    fn tipo_de_pacote(&mut self, mid: Mid, codec: Codec) -> Option<Pt> {
        self.rtc.writer(mid).and_then(|w| {
            w.payload_params()
                .find(|p| p.spec().codec == codec)
                .map(|p| p.pt())
        })
    }

    /// Mídia e tipos de pacote de vídeo para enviar: tudo o que a negociação deixou, do melhor
    /// codec para o pior.
    fn resolver_envio(&mut self, mid: Mid) {
        let Some(mut negociados) = self.rtc.writer(mid).map(|w| {
            w.payload_params()
                .filter_map(|p| Some((codec_de_video(p.spec().codec)?, p.pt())))
                .collect::<Vec<_>>()
        }) else {
            return;
        };
        negociados.sort_by_key(|(c, _)| *c);
        negociados.dedup_by_key(|(c, _)| *c);
        if !negociados.is_empty() {
            travar(&self.estado).codecs = negociados.iter().map(|(c, _)| *c).collect();
            self.envio = Some((mid, negociados));
        }
    }

    /// Mídia e tipo de pacote Opus negociados para enviar.
    fn resolver_envio_som(&mut self, mid: Mid) {
        if let Some(pt) = self.tipo_de_pacote(mid, Codec::Opus) {
            self.envio_som = Some((mid, pt));
        }
    }

    /// Tempo desde a origem comum da sessão, em unidades de 100 ns (nunca negativo).
    fn tempo_relativo(&mut self, tempo_100ns: i64) -> u64 {
        let origem = *self
            .origem
            .get_or_insert(tempo_100ns.saturating_sub(FOLGA_DA_ORIGEM_100NS));
        tempo_100ns.saturating_sub(origem).max(0) as u64
    }

    /// Roda até a sessão acabar; o motivo fica em `estado.fim`.
    pub fn rodar(mut self, fila: Receiver<Entrada>) {
        let (fim, despedida) = match self.laco(&fila) {
            Fim::Aqui(causa) => (causa.into(), Some(causa)),
            Fim::La(erro) => (erro, None),
        };
        self.despedir(despedida);
        travar(&self.estado).fim = Some(fim);
    }

    /// Avisa a outra ponta e fecha. Sem isto, ela só notaria uns 20 segundos depois.
    fn despedir(&mut self, causa: Option<Causa>) {
        if let Some(causa) = causa {
            let causa = match causa {
                Causa::VoceSaiu => Causa::PessoaSaiu,
                outra => outra,
            };
            self.avisos_a_mandar.push_back(Aviso::Fim { causa });
            self.mandar_avisos();
            let _ = self.drenar();
        }
        // `close` manda o aviso de fim do DTLS; se a sessão nem chegou a abrir, só desliga.
        if self.rtc.close().is_err() {
            self.rtc.disconnect();
        }
        let fim = Instant::now() + PRAZO_DA_DESPEDIDA;
        while self.rtc.is_alive() && Instant::now() < fim {
            match self.rtc.poll_output() {
                Ok(Output::Transmit(t)) => {
                    self.sockets.enviar(t.source, t.destination, &t.contents);
                }
                Ok(Output::Event(_)) => {}
                Ok(Output::Timeout(prazo)) => {
                    let espera = prazo.saturating_duration_since(Instant::now());
                    thread::sleep(espera.min(Duration::from_millis(10)));
                    if self
                        .rtc
                        .handle_input(Input::Timeout(Instant::now()))
                        .is_err()
                    {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    }

    fn laco(&mut self, fila: &Receiver<Entrada>) -> Fim {
        loop {
            self.cuidar_do_canal();
            let prazo = match self.drenar() {
                Ok(prazo) => prazo,
                Err(fim) => return fim,
            };
            let agora = Instant::now();
            if !self.conectada() && agora.duration_since(self.inicio) > PRAZO_PARA_CONECTAR {
                return Fim::La(classificar(
                    &self.pontas.meu_diagnostico,
                    self.pontas.outro_diagnostico.as_ref(),
                    self.recebeu,
                ));
            }
            let espera = prazo
                .saturating_duration_since(agora)
                .min(Duration::from_millis(250));
            let entrada = match fila.recv_timeout(espera) {
                Ok(entrada) => entrada,
                Err(RecvTimeoutError::Timeout) => {
                    if let Err(e) = self.rtc.handle_input(Input::Timeout(Instant::now())) {
                        return erro_webrtc(e);
                    }
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => return Fim::Aqui(Causa::VoceSaiu),
            };
            match entrada {
                Entrada::Udp {
                    dados,
                    origem,
                    destino,
                } => {
                    let Ok(contents) = dados.as_slice().try_into() else {
                        continue; // não é STUN, DTLS nem RTP: ignora
                    };
                    self.recebeu = true;
                    let recebido = Receive {
                        proto: Protocol::Udp,
                        source: origem,
                        destination: destino,
                        contents,
                    };
                    if let Err(e) = self
                        .rtc
                        .handle_input(Input::Receive(Instant::now(), recebido))
                    {
                        return erro_webrtc(e);
                    }
                }
                Entrada::Quadro(quadro) => self.enviar_quadro(quadro),
                Entrada::Som(som) => self.enviar_som(som),
                Entrada::PedirChave => self.pedir_chave(),
                Entrada::Aviso(aviso) => {
                    // Sem canal ainda: guarda, mas nunca acumula sem fim.
                    if self.avisos_a_mandar.len() < 2000 {
                        self.avisos_a_mandar.push_back(aviso);
                    }
                }
                Entrada::Parar(causa) => return Fim::Aqui(causa),
            }
        }
    }

    /// Sinal de vida, avisos guardados e a banda que a medição deve procurar.
    fn cuidar_do_canal(&mut self) {
        let desejada = travar(&self.estado).banda_desejada;
        if desejada != self.banda_pedida {
            self.banda_pedida = desejada;
            self.rtc
                .bwe()
                .set_bitrate(Bitrate::bps(0), Bitrate::bps(desejada));
        }
        if self.canal.is_none() {
            return;
        }
        if self
            .ultimo_sinal_mandado
            .is_none_or(|t| t.elapsed() >= avisos::INTERVALO_DO_SINAL)
        {
            self.ultimo_sinal_mandado = Some(Instant::now());
            let imagem = match &self.papel {
                Papel::Transmite { imagem, .. } => *travar(imagem),
                Papel::Assiste { .. } => SituacaoDaImagem::Ativa,
            };
            self.avisos_a_mandar.push_back(Aviso::Vivo { imagem });
        }
        self.mandar_avisos();
    }

    fn mandar_avisos(&mut self) {
        let Some(id) = self.canal else {
            return;
        };
        while let Some(aviso) = self.avisos_a_mandar.front() {
            let Some(mut canal) = self.rtc.channel(id) else {
                return;
            };
            match canal.write(false, &aviso.json()) {
                // Sem espaço agora: tenta de novo na próxima volta.
                Ok(false) => return,
                Ok(true) | Err(_) => {
                    self.avisos_a_mandar.pop_front();
                }
            }
        }
    }

    fn aviso(&mut self, dados: &[u8]) -> Result<(), Fim> {
        let agora = Instant::now();
        travar(&self.estado).ultimo_sinal = Some(agora);
        if !self.limite_de_avisos.passa(agora) {
            return Ok(());
        }
        match Aviso::ler(dados) {
            Some(Aviso::Fim { causa }) => {
                // Cada lado só pode dar os motivos que fazem sentido para ele.
                let vale = match self.papel {
                    Papel::Transmite { .. } => causa == Causa::PessoaSaiu,
                    Papel::Assiste { .. } => {
                        matches!(causa, Causa::TransmissaoTerminou | Causa::Removido)
                    }
                };
                Err(Fim::La(if vale {
                    causa.into()
                } else {
                    self.fim_do_outro_lado()
                }))
            }
            Some(aviso) => {
                (self.ao_avisar)(aviso);
                Ok(())
            }
            None => Ok(()),
        }
    }

    /// A outra ponta fechou sem dizer por quê.
    fn fim_do_outro_lado(&self) -> ErroRede {
        match self.papel {
            Papel::Transmite { .. } => Causa::PessoaSaiu.into(),
            Papel::Assiste { .. } => Causa::TransmissaoTerminou.into(),
        }
    }

    fn conectada(&self) -> bool {
        travar(&self.estado).conectada
    }

    /// Esvazia a saída do `Rtc` até ele pedir para esperar; devolve até quando.
    fn drenar(&mut self) -> Result<Instant, Fim> {
        loop {
            match self.rtc.poll_output() {
                Ok(Output::Timeout(prazo)) => return Ok(prazo),
                Ok(Output::Transmit(t)) => {
                    self.sockets.enviar(t.source, t.destination, &t.contents);
                }
                Ok(Output::Event(evento)) => self.evento(evento)?,
                Err(e) => return Err(erro_webrtc(e)),
            }
        }
    }

    fn evento(&mut self, evento: Event) -> Result<(), Fim> {
        match evento {
            Event::Connected => {
                if self.envio.is_none()
                    && let Some(mid) = self.mid_envio
                {
                    self.resolver_envio(mid);
                }
                let api = self.rtc.direct_api();
                let local = api.local_dtls_fingerprint().bytes.clone();
                let remota = api.remote_dtls_fingerprint().map(|f| f.bytes.clone());
                {
                    let mut estado = travar(&self.estado);
                    estado.conectada = true;
                    estado.ultimo_sinal = Some(Instant::now());
                    estado.codigo_seguranca = remota.map(|remota| {
                        codigo_de_seguranca(
                            (&local, &self.pontas.minha_identidade),
                            (&remota, &self.pontas.outra_identidade),
                        )
                    });
                }
                if let Papel::Transmite { pedido_chave, .. } = &self.papel {
                    self.esperando_chave = true;
                    pedido_chave.store(true, Ordering::Relaxed);
                }
            }
            Event::IceConnectionStateChange(IceConnectionState::Disconnected) => {
                return Err(Fim::La(Causa::Caiu.into()));
            }
            Event::Closed => return Err(Fim::La(self.fim_do_outro_lado())),
            Event::ChannelOpen(id, nome) if nome == avisos::CANAL => {
                self.canal = Some(id);
            }
            Event::ChannelData(dados) if Some(dados.id) == self.canal => {
                return self.aviso(&dados.data);
            }
            Event::EgressBitrateEstimate(BweKind::Twcc {
                estimate,
                can_probe: true,
            }) => {
                travar(&self.estado).banda = Some(estimate.as_u64());
            }
            Event::MediaAdded(midia) => match (&self.papel, midia.kind) {
                (Papel::Transmite { .. }, MediaKind::Video) => self.resolver_envio(midia.mid),
                (Papel::Transmite { .. }, MediaKind::Audio) => self.resolver_envio_som(midia.mid),
                (Papel::Assiste { .. }, MediaKind::Video) => self.recebimento = Some(midia.mid),
                (Papel::Assiste { .. }, MediaKind::Audio) => {}
            },
            Event::KeyframeRequest(_) => {
                if let Papel::Transmite { pedido_chave, .. } = &self.papel {
                    pedido_chave.store(true, Ordering::Relaxed);
                }
            }
            Event::MediaData(dados) if dados.params.spec().codec == Codec::Opus => {
                travar(&self.estado).bytes += dados.data.len() as u64;
                if let Papel::Assiste { ao_receber_som, .. } = &mut self.papel {
                    ao_receber_som(SomRecebido {
                        dados: dados.data,
                        tempo_100ns: em_100ns(dados.time),
                        chegada: dados.network_time,
                    });
                }
            }
            Event::MediaData(dados) => {
                self.recebimento.get_or_insert(dados.mid);
                let Some(codec) = codec_de_video(dados.params.spec().codec) else {
                    return Ok(());
                };
                {
                    let mut estado = travar(&self.estado);
                    estado.codec = Some(codec);
                    estado.quadros += 1;
                    estado.bytes += dados.data.len() as u64;
                }
                if !dados.contiguous {
                    // Faltou pacote no meio: a imagem fica quebrada até o próximo quadro-chave.
                    self.pedir_chave();
                }
                if let Papel::Assiste { ao_receber, .. } = &mut self.papel {
                    ao_receber(QuadroRecebido {
                        codec,
                        dados: dados.data,
                        contiguo: dados.contiguous,
                        tempo_100ns: em_100ns(dados.time),
                        chegada: dados.network_time,
                    });
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn enviar_quadro(&mut self, quadro: Quadro) {
        // O relógio comum começa em qualquer quadro, mesmo nos que serão pulados.
        let relativo = self.tempo_relativo(quadro.tempo_100ns);
        if self.envio.is_none()
            && let Some(mid) = self.mid_envio
        {
            self.resolver_envio(mid);
        }
        let Papel::Transmite {
            pedido_chave,
            perdeu_quadro,
            imagem,
        } = &self.papel
        else {
            return;
        };
        let Some((mid, negociados)) = &self.envio else {
            return;
        };
        let Some(pt) = negociados
            .iter()
            .find(|(c, _)| *c == quadro.versao.codec)
            .map(|(_, pt)| *pt)
        else {
            return;
        };
        let mid = *mid;
        // Pausada: o que ainda estava na fila também não sai.
        if *travar(imagem) == SituacaoDaImagem::Pausada {
            self.esperando_chave = true;
            return;
        }
        {
            let estado = travar(&self.estado);
            if !estado.conectada || estado.versao != Some(quadro.versao) {
                return;
            }
        }
        if self.versao_enviada != Some(quadro.versao) {
            // Trocou de codec ou de resolução: recomeça num quadro-chave.
            self.versao_enviada = Some(quadro.versao);
            self.esperando_chave = true;
            if !quadro.chave {
                pedido_chave.store(true, Ordering::Relaxed);
            }
        }
        if perdeu_quadro.swap(false, Ordering::Relaxed) {
            self.esperando_chave = true;
            pedido_chave.store(true, Ordering::Relaxed);
        }
        if self.esperando_chave {
            if !quadro.chave {
                return;
            }
            self.esperando_chave = false;
        }
        let Some(escritor) = self.rtc.writer(mid) else {
            return;
        };
        // O RTP de vídeo conta o tempo em 90 kHz; o encoder, em unidades de 100 ns.
        let tempo = MediaTime::new(relativo * 9 / 1000, Frequency::NINETY_KHZ);
        let bytes = quadro.dados.len() as u64;
        if escritor
            .write(pt, Instant::now(), tempo, Arc::clone(&quadro.dados))
            .is_ok()
        {
            let mut estado = travar(&self.estado);
            estado.codec = Some(quadro.versao.codec);
            estado.quadros += 1;
            estado.bytes += bytes;
        }
    }

    fn enviar_som(&mut self, som: Som) {
        if self.envio_som.is_none()
            && let Some(mid) = self.mid_som
        {
            self.resolver_envio_som(mid);
        }
        let Some((mid, pt)) = self.envio_som else {
            return;
        };
        let Papel::Transmite { imagem, .. } = &self.papel else {
            return;
        };
        if *travar(imagem) == SituacaoDaImagem::Pausada || !travar(&self.estado).conectada {
            return;
        }
        // O RTP do Opus conta o tempo em 48 kHz: 100 ns × 48 000 / 10 000 000 = × 6 / 1250.
        let relativo = self.tempo_relativo(som.tempo_100ns);
        let tempo = MediaTime::new(relativo * 6 / 1250, Frequency::FORTY_EIGHT_KHZ);
        let bytes = som.dados.len() as u64;
        let Some(escritor) = self.rtc.writer(mid) else {
            return;
        };
        if escritor.write(pt, Instant::now(), tempo, som.dados).is_ok() {
            travar(&self.estado).bytes += bytes;
        }
    }

    fn pedir_chave(&mut self) {
        if !matches!(self.papel, Papel::Assiste { .. }) {
            return;
        }
        let agora = Instant::now();
        if self
            .ultimo_pedido
            .is_some_and(|t| agora.duration_since(t) < INTERVALO_DE_PEDIDOS)
        {
            return;
        }
        let Some(mid) = self.recebimento else {
            return;
        };
        if let Some(mut escritor) = self.rtc.writer(mid)
            && escritor
                .request_keyframe(None, KeyframeRequestKind::Pli)
                .is_ok()
        {
            self.ultimo_pedido = Some(agora);
        }
    }
}

/// Tempo RTP recebido em unidades de 100 ns (a mesma escala de quem transmite).
fn em_100ns(tempo: MediaTime) -> i64 {
    let frequencia = u128::from(tempo.frequency().get());
    (u128::from(tempo.numer()) * 10_000_000 / frequencia) as i64
}

/// Entrega um pacote de som a uma sessão sem bloquear quem chama (a thread da captura de som).
/// Com a fila cheia, o pacote é descartado (vira 20 ms de silêncio do outro lado).
pub fn entregar_som(fila: &SyncSender<Entrada>, som: Som) -> bool {
    !matches!(
        fila.try_send(Entrada::Som(som)),
        Err(TrySendError::Disconnected(_))
    )
}

/// Entrega um quadro a uma sessão sem bloquear quem chama (a thread do encoder). Se a fila
/// estiver cheia, descarta e marca que essa sessão precisa recomeçar de um quadro-chave.
pub fn entregar(fila: &SyncSender<Entrada>, perdeu_quadro: &AtomicBool, quadro: Quadro) -> bool {
    match fila.try_send(Entrada::Quadro(quadro)) {
        Ok(()) => true,
        Err(TrySendError::Full(_)) => {
            perdeu_quadro.store(true, Ordering::Relaxed);
            true
        }
        Err(TrySendError::Disconnected(_)) => false,
    }
}
